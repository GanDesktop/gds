//! Per-plugin isolated QuickJS-NG (`rquickjs`) runtime lifecycle, manifest validation,
//! zero-UI-blocking right-click probing, and cancellable action execution.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use rquickjs::{Array, AsyncContext, AsyncRuntime, Ctx, Function, Module, Object, Value};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::{
    i18n::LocalizedText,
    service::{
        context_actions::{Placement, matcher::matches_predicate, model::RawWhen},
        desktop::mime::MimeDatabase,
        task_manager::Scope,
    },
};

use super::{
    bindings::{
        TaskAbortHandle, await_if_promise, build_action_api_object, build_context_object,
        build_probe_object, format_caught_value, format_js_error, js_to_json, parse_icon_value,
        parse_localized_text,
    },
    host::PluginHost,
    loader::{DiscoveredPlugin, PluginSourceBundle},
    model::{
        PLUGIN_API_VERSION, PLUGIN_LOAD_TIMEOUT, PluginActionHandle, PluginActionMeta,
        PluginContext, PluginDiagnostic, PluginMenuSpec, PluginProviderMeta, PluginRuntimeConfig,
        ResolvedPluginMenu, ResolvedPluginNode, WhenSpec, compile_raw_when,
        default_action_predicate, fallback_plugin_id,
    },
};

const GLOBAL_EXPORT_KEY: &str = "__gds_plugin_export";
const GLOBAL_DYNAMIC_RUNS_KEY: &str = "__gds_dynamic_runs";
const MAX_DYNAMIC_MENU_DEPTH: usize = 4;
const MAX_DYNAMIC_MENU_NODES: usize = 128;

static MONOTONIC_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

fn now_monotonic_ms() -> u64 {
    MONOTONIC_EPOCH
        .elapsed()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

/// Lock-free bytecode interrupt controller shared with QuickJS's interrupt handler callback.
pub(crate) struct InterruptController {
    deadline_ms: AtomicU64,
    aborted: Arc<AtomicBool>,
}

impl InterruptController {
    fn new() -> Self {
        Self {
            deadline_ms: AtomicU64::new(0),
            aborted: Arc::new(AtomicBool::new(false)),
        }
    }

    fn arm_timeout(&self, duration: Duration) {
        self.aborted.store(false, Ordering::Relaxed);
        let dur_ms = duration.as_millis().min(u128::from(u64::MAX)) as u64;
        self.deadline_ms.store(
            now_monotonic_ms().saturating_add(dur_ms).max(1),
            Ordering::Relaxed,
        );
    }

    fn disarm(&self) {
        self.deadline_ms.store(0, Ordering::Relaxed);
        self.aborted.store(false, Ordering::Relaxed);
    }

    fn aborted_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.aborted)
    }

    fn is_timed_out(&self) -> bool {
        let deadline = self.deadline_ms.load(Ordering::Relaxed);
        deadline != 0 && now_monotonic_ms() >= deadline
    }
}

struct CancelBridgeGuard {
    watcher: Option<crate::service::task_manager::Task<()>>,
    interrupt: Arc<InterruptController>,
}

impl CancelBridgeGuard {
    fn arm(
        scope: &Scope,
        interrupt: Arc<InterruptController>,
        timeout: Option<Duration>,
        cancel: CancellationToken,
    ) -> Self {
        match timeout {
            Some(dur) => interrupt.arm_timeout(dur),
            None => interrupt.disarm(),
        }
        if cancel.is_cancelled() {
            interrupt.aborted.store(true, Ordering::Relaxed);
            return Self {
                watcher: None,
                interrupt,
            };
        }
        let aborted = Arc::clone(&interrupt.aborted);
        let watcher = scope.has_runtime().then(|| {
            scope.spawn_named("Bridge JS plugin cancellation", async move {
                cancel.cancelled().await;
                aborted.store(true, Ordering::Relaxed);
            })
        });
        Self { watcher, interrupt }
    }
}

impl Drop for CancelBridgeGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.watcher.take() {
            handle.abort();
        }
        self.interrupt.disarm();
    }
}

/// Live QuickJS runtime + context holding one evaluated plugin module and its dynamic callbacks.
pub struct ProbeSession {
    runtime: AsyncRuntime,
    context: AsyncContext,
    interrupt: Arc<InterruptController>,
    next_callback_token: AtomicU64,
}

impl ProbeSession {
    async fn spawn(
        source: &PluginSourceBundle,
        config: PluginRuntimeConfig,
        scope: &Scope,
        cancel: CancellationToken,
    ) -> Result<Self, String> {
        let runtime = AsyncRuntime::new()
            .map_err(|err| format!("cannot initialize QuickJS runtime: {err}"))?;
        runtime.set_memory_limit(config.memory_limit_bytes).await;
        runtime.set_max_stack_size(config.max_stack_bytes).await;
        runtime.set_loader(source.resolver(), source.loader()).await;

        let interrupt = Arc::new(InterruptController::new());
        {
            let ctl = Arc::clone(&interrupt);
            runtime
                .set_interrupt_handler(Some(Box::new(move || {
                    if ctl.aborted.load(Ordering::Relaxed) {
                        return true;
                    }
                    let deadline = ctl.deadline_ms.load(Ordering::Relaxed);
                    deadline != 0 && now_monotonic_ms() >= deadline
                })))
                .await;
        }

        let context = AsyncContext::full(&runtime)
            .await
            .map_err(|err| format!("cannot create QuickJS context: {err}"))?;

        let _guard = CancelBridgeGuard::arm(
            scope,
            Arc::clone(&interrupt),
            Some(PLUGIN_LOAD_TIMEOUT),
            cancel,
        );

        let entry_name = source.entry_module_name.clone();
        let entry_source = source
            .modules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&entry_name)
            .cloned()
            .ok_or_else(|| format!("missing entry source `{entry_name}`"))?;

        let eval_res = context
            .async_with(async |ctx| -> Result<(), String> {
                let module = Module::declare(ctx.clone(), entry_name, entry_source)
                    .map_err(|err| format_js_error(&ctx, err))?;
                let (evaluated, promise) =
                    module.eval().map_err(|err| format_js_error(&ctx, err))?;
                let _ = promise
                    .into_future::<Value<'_>>()
                    .await
                    .map_err(|err| format_js_error(&ctx, err))?;
                let default_export: Value<'_> = evaluated
                    .get("default")
                    .map_err(|err| format_js_error(&ctx, err))?;
                if !default_export.is_object() {
                    return Err("plugin must `export default { apiVersion: 1, ... }`".to_owned());
                }
                let globals = ctx.globals();
                globals
                    .set(GLOBAL_EXPORT_KEY, default_export)
                    .map_err(|err| format_js_error(&ctx, err))?;
                let runs_map =
                    Object::new(ctx.clone()).map_err(|err| format_js_error(&ctx, err))?;
                globals
                    .set(GLOBAL_DYNAMIC_RUNS_KEY, runs_map)
                    .map_err(|err| format_js_error(&ctx, err))?;
                Ok(())
            })
            .await;

        match eval_res {
            Ok(Ok(())) => Ok(Self {
                runtime,
                context,
                interrupt,
                next_callback_token: AtomicU64::new(1),
            }),
            Ok(Err(msg)) => {
                if interrupt.is_timed_out() {
                    Err(format!(
                        "plugin load timed out after {}ms",
                        PLUGIN_LOAD_TIMEOUT.as_millis()
                    ))
                } else {
                    Err(msg)
                }
            }
            Err(job_err) => {
                let msg = context
                    .with(|ctx| match job_err.into_value(&ctx) {
                        Ok(val) => format_caught_value(&ctx, val),
                        Err(err) => err.to_string(),
                    })
                    .await;
                Err(msg)
            }
        }
    }
}

/// Validated, hot-reloadable JS plugin ready for static matching, async probing, and execution.
pub struct LoadedPlugin {
    pub id: String,
    pub name: Option<LocalizedText>,
    pub entry_path: PathBuf,
    pub user_owned: bool,
    pub menus: Vec<PluginMenuSpec>,
    pub(crate) actions: Vec<PluginActionMeta>,
    pub(crate) providers: Vec<PluginProviderMeta>,
    source_bundle: PluginSourceBundle,
    config: PluginRuntimeConfig,
    probe_slot: AsyncMutex<Option<Arc<ProbeSession>>>,
}

impl std::fmt::Debug for LoadedPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedPlugin")
            .field("id", &self.id)
            .field("entry_path", &self.entry_path)
            .field("actions", &self.actions.len())
            .field("providers", &self.providers.len())
            .finish()
    }
}

/// Compile, evaluate, and validate one discovered JS plugin into an immutable [`LoadedPlugin`].
pub(crate) async fn load_plugin(
    discovered: &DiscoveredPlugin,
    config: PluginRuntimeConfig,
    scope: &Scope,
    try_exec_cache: &mut HashMap<String, bool>,
) -> Result<Arc<LoadedPlugin>, PluginDiagnostic> {
    let source_bundle = PluginSourceBundle::new(discovered);
    let session = ProbeSession::spawn(&source_bundle, config, scope, scope.token())
        .await
        .map_err(|message| PluginDiagnostic {
            path: discovered.entry_path.clone(),
            message,
        })?;

    let fallback_id = if discovered.key.is_empty() {
        fallback_plugin_id(&discovered.entry_path)
    } else {
        discovered.key.clone()
    };
    let extracted = session
        .context
        .with(|ctx| extract_plugin_manifest(&ctx, &fallback_id))
        .await
        .map_err(|message| PluginDiagnostic {
            path: discovered.entry_path.clone(),
            message,
        })?;

    let mut actions = Vec::with_capacity(extracted.actions.len());
    for raw in extracted.actions {
        let when = match raw.when {
            ExtractedWhen::Default => WhenSpec::Static(default_action_predicate()),
            ExtractedWhen::DynamicFn => WhenSpec::DynamicFn,
            ExtractedWhen::StaticRaw(raw_when) => {
                match compile_raw_when(&format!("action `{}`", raw.id), raw_when, try_exec_cache) {
                    Ok(Some(pred)) => WhenSpec::Static(pred),
                    Ok(None) => continue, // `tryExec` missing: hide cleanly
                    Err(message) => {
                        return Err(PluginDiagnostic {
                            path: discovered.entry_path.clone(),
                            message,
                        });
                    }
                }
            }
        };
        actions.push(PluginActionMeta {
            index: raw.index,
            id: raw.id,
            submenu: raw.submenu,
            placement: raw.placement,
            order: raw.order,
            destructive: raw.destructive,
            when,
            static_label: raw.static_label,
            static_tooltip: raw.static_tooltip,
            static_icon: raw.static_icon,
            static_disabled: raw.static_disabled,
            has_resolve: raw.has_resolve,
        });
    }

    let mut providers = Vec::with_capacity(extracted.providers.len());
    for raw in extracted.providers {
        let when = match raw.when {
            ExtractedWhen::Default => WhenSpec::Static(default_action_predicate()),
            ExtractedWhen::DynamicFn => WhenSpec::DynamicFn,
            ExtractedWhen::StaticRaw(raw_when) => {
                match compile_raw_when(&format!("provider `{}`", raw.id), raw_when, try_exec_cache)
                {
                    Ok(Some(pred)) => WhenSpec::Static(pred),
                    Ok(None) => continue,
                    Err(message) => {
                        return Err(PluginDiagnostic {
                            path: discovered.entry_path.clone(),
                            message,
                        });
                    }
                }
            }
        };
        providers.push(PluginProviderMeta {
            index: raw.index,
            id: raw.id,
            submenu: raw.submenu,
            placement: raw.placement,
            order: raw.order,
            when,
        });
    }

    providers.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    let menus = break_menu_cycles(extracted.menus);

    Ok(Arc::new(LoadedPlugin {
        id: extracted.id,
        name: extracted.name,
        entry_path: discovered.entry_path.clone(),
        user_owned: discovered.user_owned,
        menus,
        actions,
        providers,
        source_bundle,
        config,
        probe_slot: AsyncMutex::new(Some(Arc::new(session))),
    }))
}

enum ExtractedWhen {
    Default,
    DynamicFn,
    StaticRaw(RawWhen),
}

struct ExtractedAction {
    index: usize,
    id: String,
    submenu: Option<String>,
    placement: Placement,
    order: i32,
    destructive: bool,
    when: ExtractedWhen,
    static_label: Option<LocalizedText>,
    static_tooltip: Option<Option<LocalizedText>>,
    static_icon: Option<Option<crate::service::context_actions::IconSpec>>,
    static_disabled: Option<bool>,
    has_resolve: bool,
}

struct ExtractedProvider {
    index: usize,
    id: String,
    submenu: Option<String>,
    placement: Placement,
    order: i32,
    when: ExtractedWhen,
}

struct ExtractedManifest {
    id: String,
    name: Option<LocalizedText>,
    menus: Vec<PluginMenuSpec>,
    actions: Vec<ExtractedAction>,
    providers: Vec<ExtractedProvider>,
}

fn extract_plugin_manifest<'js>(
    ctx: &Ctx<'js>,
    fallback_id: &str,
) -> Result<ExtractedManifest, String> {
    let export_val: Value<'js> = ctx
        .globals()
        .get(GLOBAL_EXPORT_KEY)
        .map_err(|err| format_js_error(ctx, err))?;
    let Some(export_obj) = export_val.as_object() else {
        return Err("plugin default export must be an object".to_owned());
    };

    let version: u32 = export_obj
        .get::<_, Option<u32>>("apiVersion")
        .map_err(|err| format_js_error(ctx, err))?
        .ok_or_else(|| format!("plugin must declare `apiVersion: {PLUGIN_API_VERSION}`"))?;
    if version != PLUGIN_API_VERSION {
        return Err(format!(
            "unsupported plugin apiVersion {version} (expected {PLUGIN_API_VERSION})"
        ));
    }

    let id = export_obj
        .get::<_, Option<String>>("id")
        .map_err(|err| format_js_error(ctx, err))?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_id.to_owned());

    let name_val: Value<'js> = export_obj
        .get("name")
        .map_err(|err| format_js_error(ctx, err))?;
    let name = if name_val.is_null() || name_val.is_undefined() {
        None
    } else {
        Some(parse_localized_text(&name_val)?)
    };

    // Menus
    let mut menus = Vec::new();
    let mut seen_menu_ids = HashSet::new();
    if let Some(menus_arr) = export_obj
        .get::<_, Option<Array<'js>>>("menus")
        .map_err(|err| format_js_error(ctx, err))?
    {
        for (idx, item) in menus_arr.iter::<Value<'js>>().enumerate() {
            let val = item.map_err(|err| format_js_error(ctx, err))?;
            let Some(obj) = val.as_object() else {
                return Err(format!("menus[{idx}] must be an object"));
            };
            let menu_id = obj
                .get::<_, Option<String>>("id")
                .map_err(|err| format_js_error(ctx, err))?
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("menus[{idx}] requires a non-empty `id`"))?;
            if !seen_menu_ids.insert(menu_id.clone()) {
                return Err(format!("duplicate menu id `{menu_id}`"));
            }
            let label_val: Value<'js> =
                obj.get("label").map_err(|err| format_js_error(ctx, err))?;
            let label = parse_localized_text(&label_val)
                .map_err(|err| format!("menu `{menu_id}` label: {err}"))?;
            if !label.has_content() {
                return Err(format!("menu `{menu_id}` has an empty label"));
            }
            let icon_val: Value<'js> = obj.get("icon").map_err(|err| format_js_error(ctx, err))?;
            let icon = parse_icon_value(&icon_val)
                .map_err(|err| format!("menu `{menu_id}` icon: {err}"))?;
            let parent = obj
                .get::<_, Option<String>>("parent")
                .map_err(|err| format_js_error(ctx, err))?
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let placement = parse_placement(obj, &format!("menu `{menu_id}`"))?;
            let order = obj
                .get::<_, Option<i32>>("order")
                .map_err(|err| format_js_error(ctx, err))?
                .unwrap_or(0);
            menus.push(PluginMenuSpec {
                id: menu_id,
                label,
                icon,
                parent,
                placement,
                order,
            });
        }
    }

    // Actions
    let mut actions = Vec::new();
    let mut seen_action_ids = HashSet::new();
    if let Some(actions_arr) = export_obj
        .get::<_, Option<Array<'js>>>("actions")
        .map_err(|err| format_js_error(ctx, err))?
    {
        for (index, item) in actions_arr.iter::<Value<'js>>().enumerate() {
            let val = item.map_err(|err| format_js_error(ctx, err))?;
            let Some(obj) = val.as_object() else {
                return Err(format!("actions[{index}] must be an object"));
            };
            let action_id = obj
                .get::<_, Option<String>>("id")
                .map_err(|err| format_js_error(ctx, err))?
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("actions[{index}] requires a non-empty `id`"))?;
            if !seen_action_ids.insert(action_id.clone()) {
                return Err(format!("duplicate action id `{action_id}`"));
            }
            let run_val: Value<'js> = obj.get("run").map_err(|err| format_js_error(ctx, err))?;
            if !run_val.is_function() {
                return Err(format!(
                    "action `{action_id}` requires a `run(ctx, api)` function"
                ));
            }

            let label_val: Value<'js> =
                obj.get("label").map_err(|err| format_js_error(ctx, err))?;
            let static_label = if label_val.is_function() {
                None
            } else {
                let parsed = parse_localized_text(&label_val)
                    .map_err(|err| format!("action `{action_id}` label: {err}"))?;
                if !parsed.has_content() {
                    return Err(format!("action `{action_id}` has an empty label"));
                }
                Some(parsed)
            };

            let tooltip_val: Value<'js> = obj
                .get("tooltip")
                .map_err(|err| format_js_error(ctx, err))?;
            let static_tooltip = if tooltip_val.is_function() {
                None
            } else if tooltip_val.is_null() || tooltip_val.is_undefined() {
                Some(None)
            } else {
                let parsed = parse_localized_text(&tooltip_val)
                    .map_err(|err| format!("action `{action_id}` tooltip: {err}"))?;
                Some(parsed.has_content().then_some(parsed))
            };

            let icon_val: Value<'js> = obj.get("icon").map_err(|err| format_js_error(ctx, err))?;
            let static_icon = if icon_val.is_function() {
                None
            } else {
                Some(
                    parse_icon_value(&icon_val)
                        .map_err(|err| format!("action `{action_id}` icon: {err}"))?,
                )
            };

            let disabled_val: Value<'js> = obj
                .get("disabled")
                .map_err(|err| format_js_error(ctx, err))?;
            let static_disabled = if disabled_val.is_function() {
                None
            } else if disabled_val.is_null() || disabled_val.is_undefined() {
                Some(false)
            } else if let Some(flag) = disabled_val.as_bool() {
                Some(flag)
            } else {
                return Err(format!(
                    "action `{action_id}` disabled must be a boolean or function"
                ));
            };

            let resolve_val: Value<'js> = obj
                .get("resolve")
                .map_err(|err| format_js_error(ctx, err))?;
            let has_resolve = if resolve_val.is_null() || resolve_val.is_undefined() {
                false
            } else if resolve_val.is_function() {
                true
            } else {
                return Err(format!("action `{action_id}` resolve must be a function"));
            };

            let when = extract_when_field(obj, &format!("action `{action_id}`"))?;
            let submenu = obj
                .get::<_, Option<String>>("submenu")
                .map_err(|err| format_js_error(ctx, err))?
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let placement = parse_placement(obj, &format!("action `{action_id}`"))?;
            let order = obj
                .get::<_, Option<i32>>("order")
                .map_err(|err| format_js_error(ctx, err))?
                .unwrap_or(0);
            let destructive = obj
                .get::<_, Option<bool>>("destructive")
                .map_err(|err| format_js_error(ctx, err))?
                .unwrap_or(false);

            actions.push(ExtractedAction {
                index,
                id: action_id,
                submenu,
                placement,
                order,
                destructive,
                when,
                static_label,
                static_tooltip,
                static_icon,
                static_disabled,
                has_resolve,
            });
        }
    }

    // Providers
    let mut providers = Vec::new();
    let mut seen_provider_ids = HashSet::new();
    if let Some(providers_arr) = export_obj
        .get::<_, Option<Array<'js>>>("providers")
        .map_err(|err| format_js_error(ctx, err))?
    {
        for (index, item) in providers_arr.iter::<Value<'js>>().enumerate() {
            let val = item.map_err(|err| format_js_error(ctx, err))?;
            let Some(obj) = val.as_object() else {
                return Err(format!("providers[{index}] must be an object"));
            };
            let provider_id = obj
                .get::<_, Option<String>>("id")
                .map_err(|err| format_js_error(ctx, err))?
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("providers[{index}] requires a non-empty `id`"))?;
            if !seen_provider_ids.insert(provider_id.clone()) {
                return Err(format!("duplicate provider id `{provider_id}`"));
            }
            let resolve_val: Value<'js> = obj
                .get("resolve")
                .map_err(|err| format_js_error(ctx, err))?;
            if !resolve_val.is_function() {
                return Err(format!(
                    "provider `{provider_id}` requires a `resolve(ctx, probe)` function"
                ));
            }
            let when = extract_when_field(obj, &format!("provider `{provider_id}`"))?;
            let submenu = obj
                .get::<_, Option<String>>("submenu")
                .map_err(|err| format_js_error(ctx, err))?
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let placement = parse_placement(obj, &format!("provider `{provider_id}`"))?;
            let order = obj
                .get::<_, Option<i32>>("order")
                .map_err(|err| format_js_error(ctx, err))?
                .unwrap_or(0);

            providers.push(ExtractedProvider {
                index,
                id: provider_id,
                submenu,
                placement,
                order,
                when,
            });
        }
    }

    Ok(ExtractedManifest {
        id,
        name,
        menus,
        actions,
        providers,
    })
}

fn extract_when_field<'js>(obj: &Object<'js>, owner: &str) -> Result<ExtractedWhen, String> {
    let val: Value<'js> = obj
        .get("when")
        .map_err(|err| format!("{owner} when: {err}"))?;
    if val.is_null() || val.is_undefined() {
        return Ok(ExtractedWhen::Default);
    }
    if val.is_function() {
        return Ok(ExtractedWhen::DynamicFn);
    }
    let json = js_to_json(&val, 0).map_err(|err| format!("{owner} when: {err}"))?;
    let raw: RawWhen =
        serde_json::from_value(json).map_err(|err| format!("{owner} when: {err}"))?;
    Ok(ExtractedWhen::StaticRaw(raw))
}

fn parse_placement<'js>(obj: &Object<'js>, owner: &str) -> Result<Placement, String> {
    let raw = obj
        .get::<_, Option<String>>("placement")
        .map_err(|err| format!("{owner} placement: {err}"))?;
    match raw.as_deref() {
        None | Some("actions") => Ok(Placement::Actions),
        Some("top_level") => Ok(Placement::TopLevel),
        Some(other) => Err(format!(
            "{owner}: invalid placement `{other}` (expected `actions` or `top_level`)"
        )),
    }
}

fn break_menu_cycles(mut menus: Vec<PluginMenuSpec>) -> Vec<PluginMenuSpec> {
    let parent_by_id: HashMap<String, Option<String>> = menus
        .iter()
        .map(|m| (m.id.clone(), m.parent.clone()))
        .collect();
    for menu in &mut menus {
        let mut visited = HashSet::new();
        visited.insert(menu.id.as_str());
        let mut cursor = menu.parent.as_deref();
        let mut cyclic = false;
        while let Some(parent_id) = cursor {
            if !visited.insert(parent_id) {
                cyclic = true;
                break;
            }
            cursor = parent_by_id.get(parent_id).and_then(|p| p.as_deref());
        }
        if cyclic {
            menu.parent = None;
        }
    }
    menus
}

impl LoadedPlugin {
    /// Zero-JS-overhead static matching for pure-static `actions` in this plugin.
    #[must_use]
    pub fn collect_static_menu(
        self: &Arc<Self>,
        snap: &PluginContext,
        mime_db: &MimeDatabase,
    ) -> ResolvedPluginMenu {
        let borrowed = snap.borrow_items();
        let selection = snap.as_selection(&borrowed);

        let mut placements: Vec<(Option<String>, Placement, ResolvedPluginNode)> = Vec::new();
        for action in &self.actions {
            if !action.is_pure_static() {
                continue;
            }
            let WhenSpec::Static(ref pred) = action.when else {
                continue;
            };
            if !matches_predicate(pred, &selection, mime_db) {
                continue;
            }
            let Some(label) = action
                .static_label
                .as_ref()
                .and_then(|t| t.resolve(&snap.locales))
            else {
                continue;
            };
            let tooltip = action
                .static_tooltip
                .as_ref()
                .and_then(Option::as_ref)
                .and_then(|t| t.resolve(&snap.locales));
            let icon = action.static_icon.clone().flatten();
            let disabled = action.static_disabled.unwrap_or(false);

            placements.push((
                action.submenu.clone(),
                action.placement,
                ResolvedPluginNode::Item {
                    id: format!("{}:{}", self.id, action.id),
                    label,
                    tooltip,
                    icon,
                    disabled,
                    destructive: action.destructive,
                    order: action.order,
                    handle: PluginActionHandle::StaticAction {
                        plugin: Arc::clone(self),
                        action_index: action.index,
                        action_id: action.id.clone(),
                    },
                },
            ));
        }
        fold_plugin_menus(&self.menus, placements, &snap.locales)
    }

    /// True if any dynamic action or provider in this plugin requires waking QuickJS for `snap`.
    #[must_use]
    pub fn needs_js_probe(&self, snap: &PluginContext, mime_db: &MimeDatabase) -> bool {
        let borrowed = snap.borrow_items();
        let selection = snap.as_selection(&borrowed);

        let action_needs = self.actions.iter().any(|action| {
            if action.is_pure_static() {
                return false;
            }
            match &action.when {
                WhenSpec::DynamicFn => true,
                WhenSpec::Static(pred) => matches_predicate(pred, &selection, mime_db),
            }
        });
        if action_needs {
            return true;
        }
        self.providers.iter().any(|provider| match &provider.when {
            WhenSpec::DynamicFn => true,
            WhenSpec::Static(pred) => matches_predicate(pred, &selection, mime_db),
        })
    }

    /// Execute dynamic `when(ctx, probe)`, function properties, `resolve(ctx, probe)`, and
    /// `providers[].resolve(ctx, probe)` for this plugin under timeout and cancellation guards.
    pub async fn probe_dynamic_menu(
        self: &Arc<Self>,
        snap: &PluginContext,
        mime_db: Arc<MimeDatabase>,
        scope: &Scope,
        cancel: CancellationToken,
    ) -> ResolvedPluginMenu {
        if cancel.is_cancelled() || !self.needs_js_probe(snap, &mime_db) {
            return ResolvedPluginMenu::default();
        }

        let session = match self.acquire_probe_session(scope, cancel.clone()).await {
            Ok(session) => session,
            Err(err) => {
                tracing::warn!(plugin = %self.id, %err, "cannot start JS plugin probe session");
                return ResolvedPluginMenu {
                    errors: vec![format!("{}: {err}", self.id)],
                    ..ResolvedPluginMenu::default()
                };
            }
        };

        let _guard = CancelBridgeGuard::arm(
            scope,
            Arc::clone(&session.interrupt),
            Some(self.config.resolve_timeout),
            cancel.clone(),
        );

        let borrowed = snap.borrow_items();
        let selection = snap.as_selection(&borrowed);

        let candidate_actions: Vec<PluginActionMeta> = self
            .actions
            .iter()
            .filter(|action| {
                !action.is_pure_static()
                    && match &action.when {
                        WhenSpec::DynamicFn => true,
                        WhenSpec::Static(pred) => matches_predicate(pred, &selection, &mime_db),
                    }
            })
            .cloned()
            .collect();

        let candidate_providers: Vec<PluginProviderMeta> = self
            .providers
            .iter()
            .filter(|provider| match &provider.when {
                WhenSpec::DynamicFn => true,
                WhenSpec::Static(pred) => matches_predicate(pred, &selection, &mime_db),
            })
            .cloned()
            .collect();

        let plugin_arc = Arc::clone(self);
        let session_arc = Arc::clone(&session);
        let snap_owned = snap.clone();
        let locales_arc = Arc::new(snap.locales.clone());
        let scope_clone = scope.clone();
        let cancel_clone = cancel.clone();

        let probed = session
            .context
            .async_with(
                async |ctx| -> Result<
                    (
                        Vec<(Option<String>, Placement, ResolvedPluginNode)>,
                        Vec<String>,
                    ),
                    String,
                > {
                    let globals = ctx.globals();
                    let export_obj: Object<'_> = globals
                        .get(GLOBAL_EXPORT_KEY)
                        .map_err(|err| format_js_error(&ctx, err))?;
                    // Replace pending dynamic callback table so abandoned menu closures drop promptly.
                    let runs_map =
                        Object::new(ctx.clone()).map_err(|err| format_js_error(&ctx, err))?;
                    globals
                        .set(GLOBAL_DYNAMIC_RUNS_KEY, runs_map.clone())
                        .map_err(|err| format_js_error(&ctx, err))?;

                    let ctx_js = build_context_object(&ctx, &snap_owned)
                        .map_err(|err| format_js_error(&ctx, err))?;
                    let probe_js = build_probe_object(
                        &ctx,
                        scope_clone,
                        mime_db,
                        Arc::clone(&locales_arc),
                        cancel_clone.clone(),
                    )
                    .map_err(|err| format_js_error(&ctx, err))?;

                    let mut out = Vec::new();
                    let mut errors = Vec::new();

                    if !candidate_actions.is_empty()
                        && let Ok(Some(actions_arr)) =
                            export_obj.get::<_, Option<Array<'_>>>("actions")
                    {
                        for meta in &candidate_actions {
                            if cancel_clone.is_cancelled() {
                                break;
                            }
                            let Ok(action_obj) = actions_arr.get::<Object<'_>>(meta.index) else {
                                continue;
                            };
                            match evaluate_dynamic_action(
                                &ctx,
                                &plugin_arc,
                                meta,
                                &action_obj,
                                &ctx_js,
                                &probe_js,
                                &locales_arc,
                            )
                            .await
                            {
                                Ok(Some(node)) => {
                                    out.push((meta.submenu.clone(), meta.placement, node));
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    if !cancel_clone.is_cancelled() {
                                        tracing::warn!(
                                            plugin = %plugin_arc.id,
                                            action = %meta.id,
                                            %err,
                                            "JS plugin action probe failed"
                                        );
                                        errors.push(format!(
                                            "{} ({}): {err}",
                                            plugin_arc.id, meta.id
                                        ));
                                    }
                                }
                            }
                        }
                    }

                    if !candidate_providers.is_empty()
                        && let Ok(Some(providers_arr)) =
                            export_obj.get::<_, Option<Array<'_>>>("providers")
                    {
                        let mut node_budget = MAX_DYNAMIC_MENU_NODES;
                        for meta in &candidate_providers {
                            if cancel_clone.is_cancelled() || node_budget == 0 {
                                break;
                            }
                            let Ok(provider_obj) = providers_arr.get::<Object<'_>>(meta.index)
                            else {
                                continue;
                            };
                            match evaluate_provider(
                                &ctx,
                                &plugin_arc,
                                &session_arc,
                                meta,
                                &provider_obj,
                                &runs_map,
                                &ctx_js,
                                &probe_js,
                                &locales_arc,
                                &mut node_budget,
                            )
                            .await
                            {
                                Ok(nodes) => {
                                    for node in nodes {
                                        out.push((meta.submenu.clone(), meta.placement, node));
                                    }
                                }
                                Err(err) => {
                                    if !cancel_clone.is_cancelled() {
                                        tracing::warn!(
                                            plugin = %plugin_arc.id,
                                            provider = %meta.id,
                                            %err,
                                            "JS plugin provider probe failed"
                                        );
                                        errors.push(format!(
                                            "{} ({}): {err}",
                                            plugin_arc.id, meta.id
                                        ));
                                    }
                                }
                            }
                        }
                    }

                    Ok((out, errors))
                },
            )
            .await;

        let timed_out = session.interrupt.is_timed_out();
        let (placements, mut errors) = match probed {
            Ok(Ok((items, errs))) => (items, errs),
            Ok(Err(err)) => {
                let mut errs = Vec::new();
                if !cancel.is_cancelled() {
                    tracing::warn!(plugin = %self.id, %err, "JS plugin probe failed");
                    errs.push(format!("{}: {err}", self.id));
                }
                (Vec::new(), errs)
            }
            Err(job_err) => {
                let mut errs = Vec::new();
                if !cancel.is_cancelled() {
                    let msg = session
                        .context
                        .with(|ctx| match job_err.into_value(&ctx) {
                            Ok(val) => format_caught_value(&ctx, val),
                            Err(err) => err.to_string(),
                        })
                        .await;
                    tracing::warn!(plugin = %self.id, err = %msg, "JS plugin async job failed during probe");
                    errs.push(format!("{}: {msg}", self.id));
                }
                (Vec::new(), errs)
            }
        };

        if timed_out && !cancel.is_cancelled() {
            let timeout_msg = format!(
                "{}: menu probe timed out after {}ms",
                self.id,
                self.config.resolve_timeout.as_millis()
            );
            tracing::warn!(%timeout_msg);
            errors.clear();
            errors.push(timeout_msg);
        }

        let mut menu = fold_plugin_menus(&self.menus, placements, &snap.locales);
        menu.errors = errors;
        menu
    }

    async fn acquire_probe_session(
        &self,
        scope: &Scope,
        cancel: CancellationToken,
    ) -> Result<Arc<ProbeSession>, String> {
        let mut guard = self.probe_slot.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(Arc::clone(existing));
        }
        let fresh =
            Arc::new(ProbeSession::spawn(&self.source_bundle, self.config, scope, cancel).await?);
        *guard = Some(Arc::clone(&fresh));
        Ok(fresh)
    }

    async fn detach_probe_session_if_same(&self, target: &Arc<ProbeSession>) {
        let mut guard = self.probe_slot.lock().await;
        if let Some(current) = guard.as_ref()
            && Arc::ptr_eq(current, target)
        {
            *guard = None;
        }
    }
}

async fn evaluate_dynamic_action<'js>(
    ctx: &Ctx<'js>,
    plugin: &Arc<LoadedPlugin>,
    meta: &PluginActionMeta,
    action_obj: &Object<'js>,
    ctx_js: &Object<'js>,
    probe_js: &Object<'js>,
    locales: &[String],
) -> Result<Option<ResolvedPluginNode>, String> {
    if matches!(meta.when, WhenSpec::DynamicFn) {
        let when_fn: Function<'js> = action_obj
            .get("when")
            .map_err(|err| format_js_error(ctx, err))?;
        let raw = when_fn
            .call::<_, Value<'js>>((ctx_js.clone(), probe_js.clone()))
            .map_err(|err| format_js_error(ctx, err))?;
        let settled = await_if_promise(raw)
            .await
            .map_err(|err| format_js_error(ctx, err))?;
        if !is_js_truthy(&settled) {
            return Ok(None);
        }
    }

    let mut label = match &meta.static_label {
        Some(text) => text.resolve(locales),
        None => {
            let f: Function<'js> = action_obj
                .get("label")
                .map_err(|err| format_js_error(ctx, err))?;
            let val = f
                .call::<_, Value<'js>>((ctx_js.clone(),))
                .map_err(|err| format_js_error(ctx, err))?;
            parse_localized_text(&val)?.resolve(locales)
        }
    };

    let mut tooltip = match &meta.static_tooltip {
        Some(opt) => opt.as_ref().and_then(|t| t.resolve(locales)),
        None => {
            let f: Function<'js> = action_obj
                .get("tooltip")
                .map_err(|err| format_js_error(ctx, err))?;
            let val = f
                .call::<_, Value<'js>>((ctx_js.clone(),))
                .map_err(|err| format_js_error(ctx, err))?;
            if val.is_null() || val.is_undefined() {
                None
            } else {
                parse_localized_text(&val)?.resolve(locales)
            }
        }
    };

    let mut icon = match &meta.static_icon {
        Some(opt) => opt.clone(),
        None => {
            let f: Function<'js> = action_obj
                .get("icon")
                .map_err(|err| format_js_error(ctx, err))?;
            let val = f
                .call::<_, Value<'js>>((ctx_js.clone(),))
                .map_err(|err| format_js_error(ctx, err))?;
            parse_icon_value(&val)?
        }
    };

    let mut disabled = match meta.static_disabled {
        Some(flag) => flag,
        None => {
            let f: Function<'js> = action_obj
                .get("disabled")
                .map_err(|err| format_js_error(ctx, err))?;
            let val = f
                .call::<_, Value<'js>>((ctx_js.clone(),))
                .map_err(|err| format_js_error(ctx, err))?;
            is_js_truthy(&val)
        }
    };
    let mut destructive = meta.destructive;

    if meta.has_resolve {
        let resolve_fn: Function<'js> = action_obj
            .get("resolve")
            .map_err(|err| format_js_error(ctx, err))?;
        let raw = resolve_fn
            .call::<_, Value<'js>>((ctx_js.clone(), probe_js.clone()))
            .map_err(|err| format_js_error(ctx, err))?;
        let settled = await_if_promise(raw)
            .await
            .map_err(|err| format_js_error(ctx, err))?;
        if settled.is_null() || settled.as_bool() == Some(false) {
            return Ok(None);
        }
        if let Some(patch) = settled.as_object() {
            if let Ok(v) = patch.get::<_, Value<'js>>("label")
                && !v.is_undefined()
                && !v.is_null()
            {
                label = parse_localized_text(&v)?.resolve(locales);
            }
            if let Ok(v) = patch.get::<_, Value<'js>>("tooltip")
                && !v.is_undefined()
            {
                tooltip = if v.is_null() {
                    None
                } else {
                    parse_localized_text(&v)?.resolve(locales)
                };
            }
            if let Ok(v) = patch.get::<_, Value<'js>>("icon")
                && !v.is_undefined()
            {
                icon = parse_icon_value(&v)?;
            }
            if let Ok(Some(flag)) = patch.get::<_, Option<bool>>("disabled") {
                disabled = flag;
            }
            if let Ok(Some(flag)) = patch.get::<_, Option<bool>>("destructive") {
                destructive = flag;
            }
        }
    }

    let Some(label) = label else {
        return Ok(None);
    };

    Ok(Some(ResolvedPluginNode::Item {
        id: format!("{}:{}", plugin.id, meta.id),
        label,
        tooltip,
        icon,
        disabled,
        destructive,
        order: meta.order,
        handle: PluginActionHandle::StaticAction {
            plugin: Arc::clone(plugin),
            action_index: meta.index,
            action_id: meta.id.clone(),
        },
    }))
}

#[allow(clippy::too_many_arguments)]
async fn evaluate_provider<'js>(
    ctx: &Ctx<'js>,
    plugin: &Arc<LoadedPlugin>,
    session: &Arc<ProbeSession>,
    meta: &PluginProviderMeta,
    provider_obj: &Object<'js>,
    runs_map: &Object<'js>,
    ctx_js: &Object<'js>,
    probe_js: &Object<'js>,
    locales: &[String],
    node_budget: &mut usize,
) -> Result<Vec<ResolvedPluginNode>, String> {
    if matches!(meta.when, WhenSpec::DynamicFn) {
        let when_fn: Function<'js> = provider_obj
            .get("when")
            .map_err(|err| format_js_error(ctx, err))?;
        let raw = when_fn
            .call::<_, Value<'js>>((ctx_js.clone(), probe_js.clone()))
            .map_err(|err| format_js_error(ctx, err))?;
        let settled = await_if_promise(raw)
            .await
            .map_err(|err| format_js_error(ctx, err))?;
        if !is_js_truthy(&settled) {
            return Ok(Vec::new());
        }
    }

    let resolve_fn: Function<'js> = provider_obj
        .get("resolve")
        .map_err(|err| format_js_error(ctx, err))?;
    let raw = resolve_fn
        .call::<_, Value<'js>>((ctx_js.clone(), probe_js.clone()))
        .map_err(|err| format_js_error(ctx, err))?;
    let settled = await_if_promise(raw)
        .await
        .map_err(|err| format_js_error(ctx, err))?;

    if settled.is_null() || settled.is_undefined() {
        return Ok(Vec::new());
    }
    let Some(arr) = settled.as_array() else {
        return Err("provider.resolve() must return an array of menu nodes or null".to_owned());
    };
    parse_dynamic_nodes(
        ctx,
        plugin,
        session,
        arr,
        runs_map,
        locales,
        0,
        meta.order,
        node_budget,
    )
}

#[allow(clippy::too_many_arguments)]
fn parse_dynamic_nodes<'js>(
    ctx: &Ctx<'js>,
    plugin: &Arc<LoadedPlugin>,
    session: &Arc<ProbeSession>,
    arr: &Array<'js>,
    runs_map: &Object<'js>,
    locales: &[String],
    depth: usize,
    default_order: i32,
    budget: &mut usize,
) -> Result<Vec<ResolvedPluginNode>, String> {
    if depth > MAX_DYNAMIC_MENU_DEPTH {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for item in arr.iter::<Value<'js>>() {
        if *budget == 0 {
            break;
        }
        let val = item.map_err(|err| format_js_error(ctx, err))?;
        let Some(obj) = val.as_object() else {
            continue;
        };
        let node_type = obj
            .get::<_, Option<String>>("type")
            .map_err(|err| format_js_error(ctx, err))?;
        match node_type.as_deref() {
            Some("separator") => {
                *budget = budget.saturating_sub(1);
                out.push(ResolvedPluginNode::Separator);
            }
            Some("submenu") => {
                let id = obj
                    .get::<_, Option<String>>("id")
                    .map_err(|err| format_js_error(ctx, err))?
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("submenu-{}", out.len()));
                let label_val: Value<'js> =
                    obj.get("label").map_err(|err| format_js_error(ctx, err))?;
                let Some(label) = parse_localized_text(&label_val)?.resolve(locales) else {
                    continue;
                };
                let icon_val: Value<'js> =
                    obj.get("icon").map_err(|err| format_js_error(ctx, err))?;
                let icon = parse_icon_value(&icon_val)?;
                let order = obj
                    .get::<_, Option<i32>>("order")
                    .map_err(|err| format_js_error(ctx, err))?
                    .unwrap_or(default_order);
                let Some(children_arr) = obj
                    .get::<_, Option<Array<'js>>>("items")
                    .map_err(|err| format_js_error(ctx, err))?
                else {
                    continue;
                };
                *budget = budget.saturating_sub(1);
                let children = parse_dynamic_nodes(
                    ctx,
                    plugin,
                    session,
                    &children_arr,
                    runs_map,
                    locales,
                    depth + 1,
                    0,
                    budget,
                )?;
                if !children.is_empty() {
                    out.push(ResolvedPluginNode::Submenu {
                        id: format!("{}:{id}", plugin.id),
                        label,
                        icon,
                        order,
                        children,
                    });
                }
            }
            None | Some("item") => {
                let id = obj
                    .get::<_, Option<String>>("id")
                    .map_err(|err| format_js_error(ctx, err))?
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("item-{}", out.len()));
                let label_val: Value<'js> =
                    obj.get("label").map_err(|err| format_js_error(ctx, err))?;
                let Some(label) = parse_localized_text(&label_val)?.resolve(locales) else {
                    continue;
                };
                let tooltip_val: Value<'js> = obj
                    .get("tooltip")
                    .map_err(|err| format_js_error(ctx, err))?;
                let tooltip = if tooltip_val.is_null() || tooltip_val.is_undefined() {
                    None
                } else {
                    parse_localized_text(&tooltip_val)?.resolve(locales)
                };
                let icon_val: Value<'js> =
                    obj.get("icon").map_err(|err| format_js_error(ctx, err))?;
                let icon = parse_icon_value(&icon_val)?;
                let disabled = obj
                    .get::<_, Option<bool>>("disabled")
                    .map_err(|err| format_js_error(ctx, err))?
                    .unwrap_or(false);
                let destructive = obj
                    .get::<_, Option<bool>>("destructive")
                    .map_err(|err| format_js_error(ctx, err))?
                    .unwrap_or(false);
                let order = obj
                    .get::<_, Option<i32>>("order")
                    .map_err(|err| format_js_error(ctx, err))?
                    .unwrap_or(default_order);
                let run_val: Value<'js> =
                    obj.get("run").map_err(|err| format_js_error(ctx, err))?;
                let Some(run_fn) = run_val.as_function() else {
                    continue;
                };

                let token = session.next_callback_token.fetch_add(1, Ordering::Relaxed);
                runs_map
                    .set(token.to_string(), run_fn.clone())
                    .map_err(|err| format_js_error(ctx, err))?;
                *budget = budget.saturating_sub(1);
                out.push(ResolvedPluginNode::Item {
                    id: format!("{}:{id}", plugin.id),
                    label,
                    tooltip,
                    icon,
                    disabled,
                    destructive,
                    order,
                    handle: PluginActionHandle::DynamicItem {
                        plugin: Arc::clone(plugin),
                        session: Arc::clone(session),
                        callback_token: token,
                        item_id: id,
                    },
                });
            }
            Some(_) => {}
        }
    }
    Ok(out)
}

fn is_js_truthy<'js>(val: &Value<'js>) -> bool {
    if val.is_null() || val.is_undefined() {
        return false;
    }
    if let Some(b) = val.as_bool() {
        return b;
    }
    if let Some(i) = val.as_int() {
        return i != 0;
    }
    if let Some(f) = val.as_float() {
        return f != 0.0 && !f.is_nan();
    }
    if let Some(s) = val.as_string() {
        return s.to_string().is_ok_and(|text| !text.is_empty());
    }
    true
}

fn fold_plugin_menus(
    menus: &[PluginMenuSpec],
    placements: Vec<(Option<String>, Placement, ResolvedPluginNode)>,
    locales: &[String],
) -> ResolvedPluginMenu {
    let menu_by_id: HashMap<&str, &PluginMenuSpec> =
        menus.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut children_by_menu: HashMap<&str, Vec<ResolvedPluginNode>> = HashMap::new();
    let mut top_level = Vec::new();
    let mut actions_submenu = Vec::new();

    for (submenu_id, placement, node) in placements {
        if let Some(sub_id) = submenu_id.as_deref()
            && let Some(menu) = menu_by_id.get(sub_id)
        {
            children_by_menu
                .entry(menu.id.as_str())
                .or_default()
                .push(node);
        } else {
            match placement {
                Placement::TopLevel => top_level.push(node),
                Placement::Actions => actions_submenu.push(node),
            }
        }
    }

    let mut menu_depths: Vec<(usize, &PluginMenuSpec)> = menus
        .iter()
        .map(|menu| (plugin_menu_depth(menu, &menu_by_id), menu))
        .collect();
    menu_depths.sort_by_key(|a| std::cmp::Reverse(a.0));

    for (_, menu) in menu_depths {
        let Some(mut children) = children_by_menu.remove(menu.id.as_str()) else {
            continue;
        };
        if children.is_empty() {
            continue;
        }
        sort_resolved_nodes(&mut children);
        let Some(label) = menu.label.resolve(locales) else {
            continue;
        };
        let node = ResolvedPluginNode::Submenu {
            id: menu.id.clone(),
            label,
            icon: menu.icon.clone(),
            order: menu.order,
            children,
        };
        if let Some(parent_id) = menu.parent.as_deref()
            && let Some(parent) = menu_by_id.get(parent_id)
        {
            children_by_menu
                .entry(parent.id.as_str())
                .or_default()
                .push(node);
        } else {
            match menu.placement {
                Placement::TopLevel => top_level.push(node),
                Placement::Actions => actions_submenu.push(node),
            }
        }
    }

    sort_resolved_nodes(&mut top_level);
    sort_resolved_nodes(&mut actions_submenu);
    ResolvedPluginMenu {
        top_level,
        actions_submenu,
        errors: Vec::new(),
    }
}

fn plugin_menu_depth(menu: &PluginMenuSpec, menus: &HashMap<&str, &PluginMenuSpec>) -> usize {
    let mut depth = 0usize;
    let mut cursor = menu.parent.as_deref();
    while let Some(parent_id) = cursor {
        depth += 1;
        if depth > menus.len() {
            break;
        }
        cursor = menus.get(parent_id).and_then(|p| p.parent.as_deref());
    }
    depth
}

fn sort_resolved_nodes(nodes: &mut [ResolvedPluginNode]) {
    if nodes
        .iter()
        .any(|n| matches!(n, ResolvedPluginNode::Separator))
    {
        // Preserve explicit separator order produced by a dynamic provider.
        return;
    }
    nodes.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
}

/// Execute a clicked JS plugin action (`StaticAction` in a fresh isolated runtime, or
/// `DynamicItem` by detaching its originating `ProbeSession`) with full cancellation support.
///
/// # Errors
/// Returns a human-readable error string if the JS action throws, hits its memory limit, or fails
/// to initialize. Cancellation returns `Ok(())`.
pub async fn execute_plugin_action(
    handle: PluginActionHandle,
    snap: PluginContext,
    mime_db: Arc<MimeDatabase>,
    host: Arc<dyn PluginHost>,
    cancel: CancellationToken,
) -> Result<(), String> {
    if cancel.is_cancelled() {
        return Ok(());
    }
    let scope = host.scope();

    let (plugin, session, target) = match handle {
        PluginActionHandle::StaticAction {
            plugin,
            action_index,
            ..
        } => {
            let fresh = Arc::new(
                ProbeSession::spawn(&plugin.source_bundle, plugin.config, &scope, cancel.clone())
                    .await?,
            );
            (plugin, fresh, RunTarget::StaticAction(action_index))
        }
        PluginActionHandle::DynamicItem {
            plugin,
            session,
            callback_token,
            ..
        } => {
            // Detach this session from the probe cache so right-click probing never waits on `run`.
            plugin.detach_probe_session_if_same(&session).await;
            (plugin, session, RunTarget::DynamicCallback(callback_token))
        }
    };

    let _guard =
        CancelBridgeGuard::arm(&scope, Arc::clone(&session.interrupt), None, cancel.clone());
    let aborted_flag = session.interrupt.aborted_flag();
    let locales_arc = Arc::new(snap.locales.clone());
    let plugin_id: Arc<str> = Arc::from(plugin.id.as_str());

    // Capture any unhandled Promise rejection (e.g. a plugin that forgets `await` on an async API
    // call) so failures are surfaced to the user instead of disappearing silently.
    let unhandled_rejections: Arc<std::sync::Mutex<Vec<String>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    {
        let rejections = Arc::clone(&unhandled_rejections);
        session
            .runtime
            .set_host_promise_rejection_tracker(Some(Box::new(
                move |ctx, _promise, reason, is_handled| {
                    let text = format_caught_value(&ctx, reason);
                    let mut list = rejections
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if is_handled {
                        if let Some(pos) = list.iter().rposition(|entry| entry == &text) {
                            list.remove(pos);
                        }
                    } else {
                        list.push(text);
                    }
                },
            )))
            .await;
    }

    let run_res = session
        .context
        .async_with(async |ctx| -> Result<(), String> {
            let abort_handle = Rc::new(TaskAbortHandle::new(aborted_flag));
            let globals = ctx.globals();
            let run_fn: Function<'_> = match target {
                RunTarget::StaticAction(action_index) => {
                    let export_obj: Object<'_> = globals
                        .get(GLOBAL_EXPORT_KEY)
                        .map_err(|err| format_js_error(&ctx, err))?;
                    let actions_arr: Array<'_> = export_obj
                        .get("actions")
                        .map_err(|err| format_js_error(&ctx, err))?;
                    let action_obj: Object<'_> = actions_arr
                        .get(action_index)
                        .map_err(|err| format_js_error(&ctx, err))?;
                    action_obj
                        .get("run")
                        .map_err(|err| format_js_error(&ctx, err))?
                }
                RunTarget::DynamicCallback(token) => {
                    let runs_map: Object<'_> = globals
                        .get(GLOBAL_DYNAMIC_RUNS_KEY)
                        .map_err(|err| format_js_error(&ctx, err))?;
                    let key = token.to_string();
                    let func: Function<'_> = runs_map.get(&key).map_err(|_| {
                        "dynamic plugin action expired before activation".to_owned()
                    })?;
                    let _ = runs_map.remove(&key);
                    func
                }
            };

            let ctx_js =
                build_context_object(&ctx, &snap).map_err(|err| format_js_error(&ctx, err))?;
            let api_js = build_action_api_object(
                &ctx,
                plugin_id,
                &snap,
                host,
                mime_db,
                locales_arc,
                cancel.clone(),
                Rc::clone(&abort_handle),
            )
            .map_err(|err| format_js_error(&ctx, err))?;

            let raw = run_fn
                .call::<_, Value<'_>>((ctx_js, api_js))
                .map_err(|err| format_js_error(&ctx, err))?;
            let settled = await_if_promise(raw).await;
            if cancel.is_cancelled() {
                abort_handle.fire_callbacks();
                return Ok(());
            }
            settled
                .map(|_| ())
                .map_err(|err| format_js_error(&ctx, err))
        })
        .await;

    // Drain any floating promises started without `await` so rejected calls surface reliably.
    if !cancel.is_cancelled() && matches!(run_res, Ok(Ok(()))) {
        let idle_job_err = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            res = session.runtime.idle() => res.err(),
        };
        if let Some(job_err) = idle_job_err
            && !cancel.is_cancelled()
        {
            let msg = session
                .context
                .with(|ctx| match job_err.into_value(&ctx) {
                    Ok(val) => format_caught_value(&ctx, val),
                    Err(err) => err.to_string(),
                })
                .await;
            session
                .runtime
                .set_host_promise_rejection_tracker(None)
                .await;
            return Err(msg);
        }
    }
    session
        .runtime
        .set_host_promise_rejection_tracker(None)
        .await;

    if cancel.is_cancelled() {
        return Ok(());
    }
    match run_res {
        Ok(Ok(())) => {
            let first_unhandled = unhandled_rejections
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .first()
                .cloned();
            if let Some(err) = first_unhandled {
                Err(format!("unhandled promise rejection: {err}"))
            } else {
                Ok(())
            }
        }
        Ok(Err(msg)) => Err(msg),
        Err(job_err) => {
            let msg = session
                .context
                .with(|ctx| match job_err.into_value(&ctx) {
                    Ok(val) => format_caught_value(&ctx, val),
                    Err(err) => err.to_string(),
                })
                .await;
            Err(msg)
        }
    }
}

enum RunTarget {
    StaticAction(usize),
    DynamicCallback(u64),
}
