use std::{
    ffi::OsString,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio_util::sync::CancellationToken;

use crate::service::{
    context_actions::{Capabilities, EntryKindFilter, TargetSurface},
    desktop::mime::MimeDatabase,
    task_manager::{Scope, Supervisor},
};

use super::{
    ConfirmRequest, HostFuture, NotifyLevel, PLUGIN_TYPES_DTS, PluginContext, PluginHost,
    PluginRuntimeConfig, PluginSearchDirs, PluginTargetItem, PromptRequest, ResolvedPluginNode,
    TerminalRequest, execute_plugin_action, load_plugins_from_dirs,
};

#[derive(Default)]
struct MockHostState {
    notifications: Vec<(String, NotifyLevel, bool)>,
    terminals: Vec<TerminalRequest>,
    selected: Vec<Vec<PathBuf>>,
    navigated: Vec<String>,
    clipboard_text: Option<String>,
    tags: Vec<String>,
    task_details: Vec<Option<String>>,
    prompt_reply: Option<String>,
    confirm_reply: bool,
}

struct MockHost {
    scope: Scope,
    state: Mutex<MockHostState>,
    detail_tx: tokio::sync::watch::Sender<Option<String>>,
}

impl MockHost {
    fn new(scope: Scope) -> Arc<Self> {
        let (detail_tx, _) = tokio::sync::watch::channel(None);
        Arc::new(Self {
            scope,
            state: Mutex::new(MockHostState {
                prompt_reply: Some("renamed.txt".to_owned()),
                confirm_reply: true,
                ..MockHostState::default()
            }),
            detail_tx,
        })
    }
}

impl PluginHost for MockHost {
    fn scope(&self) -> Scope {
        self.scope.clone()
    }

    fn notify(&self, message: String, level: NotifyLevel, desktop: bool) {
        self.state
            .lock()
            .expect("lock")
            .notifications
            .push((message, level, desktop));
    }

    fn confirm<'a>(
        &'a self,
        _req: ConfirmRequest,
        _cancel: CancellationToken,
    ) -> HostFuture<'a, bool> {
        let reply = self.state.lock().expect("lock").confirm_reply;
        Box::pin(async move { reply })
    }

    fn prompt<'a>(
        &'a self,
        _req: PromptRequest,
        _cancel: CancellationToken,
    ) -> HostFuture<'a, Option<String>> {
        let reply = self.state.lock().expect("lock").prompt_reply.clone();
        Box::pin(async move { reply })
    }

    fn open_terminal<'a>(&'a self, req: TerminalRequest) -> HostFuture<'a, Result<(), String>> {
        self.state.lock().expect("lock").terminals.push(req);
        Box::pin(async { Ok(()) })
    }

    fn set_task_label(&self, _label: String) {}

    fn set_task_detail(&self, detail: Option<String>) {
        self.state
            .lock()
            .expect("lock")
            .task_details
            .push(detail.clone());
        self.detail_tx.send_replace(detail);
    }

    fn refresh(&self) -> HostFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn navigate<'a>(&'a self, location: String) -> HostFuture<'a, Result<(), String>> {
        self.state.lock().expect("lock").navigated.push(location);
        Box::pin(async { Ok(()) })
    }

    fn open_tab<'a>(
        &'a self,
        location: String,
        _activate: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        self.state.lock().expect("lock").navigated.push(location);
        Box::pin(async { Ok(()) })
    }

    fn select_paths<'a>(
        &'a self,
        paths: Vec<PathBuf>,
        _reveal_hidden: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        self.state.lock().expect("lock").selected.push(paths);
        Box::pin(async { Ok(()) })
    }

    fn open_file<'a>(
        &'a self,
        _path: PathBuf,
        _choose_app: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn open_uri<'a>(&'a self, _uri: String) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn trash_paths<'a>(&'a self, _paths: Vec<PathBuf>) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn read_clipboard_text(&self) -> HostFuture<'_, Result<Option<String>, String>> {
        let text = self.state.lock().expect("lock").clipboard_text.clone();
        Box::pin(async move { Ok(text) })
    }

    fn write_clipboard_text<'a>(&'a self, text: String) -> HostFuture<'a, Result<(), String>> {
        self.state.lock().expect("lock").clipboard_text = Some(text);
        Box::pin(async { Ok(()) })
    }

    fn write_clipboard_files<'a>(
        &'a self,
        _paths: Vec<PathBuf>,
        _cut: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn get_tags<'a>(&'a self, _path: PathBuf) -> HostFuture<'a, Result<Vec<String>, String>> {
        let tags = self.state.lock().expect("lock").tags.clone();
        Box::pin(async move { Ok(tags) })
    }

    fn set_tags<'a>(
        &'a self,
        _path: PathBuf,
        tags: Vec<String>,
    ) -> HostFuture<'a, Result<(), String>> {
        self.state.lock().expect("lock").tags = tags;
        Box::pin(async { Ok(()) })
    }

    fn spawn_detached<'a>(
        &'a self,
        _argv: Vec<OsString>,
        _cwd: PathBuf,
        _env: Vec<(OsString, OsString)>,
        _external_terminal: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

fn sample_selection_ctx(dir: &std::path::Path, file_name: &str, mime: &str) -> PluginContext {
    let path = dir.join(file_name);
    PluginContext {
        surface: TargetSurface::Selection,
        current_dir: Some(dir.to_path_buf()),
        current_dir_uri: Some(format!("file://{}", dir.display())),
        current_dir_scheme: "file".to_owned(),
        current_dir_capabilities: Capabilities {
            readable: true,
            writable: true,
            executable: true,
            owner: true,
            local: true,
        },
        home_dir: Some(dir.to_path_buf()),
        locale: "zh-CN".to_owned(),
        locales: vec!["zh_CN".to_owned(), "zh".to_owned()],
        items: vec![PluginTargetItem {
            path: Some(path.clone()),
            uri: format!("file://{}", path.display()),
            scheme: "file".to_owned(),
            file_name: OsString::from(file_name),
            parent_dir: Some(dir.to_path_buf()),
            kind: EntryKindFilter::File,
            mime: mime.to_owned(),
            size: Some(42),
            modified_ms: Some(1_700_000_000_000),
            capabilities: Capabilities {
                readable: true,
                writable: true,
                executable: false,
                owner: true,
                local: true,
            },
        }],
    }
}

#[test]
fn bundled_dts_declares_plugin_v1_interfaces() {
    assert!(PLUGIN_TYPES_DTS.contains("export interface Plugin"));
    assert!(PLUGIN_TYPES_DTS.contains("export type WhenCondition = WhenFn | WhenPredicate;"));
    assert!(PLUGIN_TYPES_DTS.contains("isSubclass(mime: string, supertype: string): boolean;"));
}

#[test]
fn function_when_dynamic_providers_and_host_api_round_trip() {
    let temp = tempfile::tempdir().expect("tempdir");
    let plugins_dir = temp.path().join("plugins");
    let work_dir = temp.path().join("project");
    let nested_dir = work_dir.join("src");
    fs::create_dir_all(&plugins_dir).expect("create plugins");
    fs::create_dir_all(&nested_dir).expect("create project");
    fs::write(
        work_dir.join("package.json"),
        r#"{"scripts":{"build":"echo ok","test":"echo t"}}"#,
    )
    .expect("write package.json");
    fs::write(nested_dir.join("main.txt"), "hello world").expect("write main.txt");

    // Directory plugin with relative helper import + sync/async `when` + `provider` + full `api`.
    let dir_plugin = plugins_dir.join("dev-kit");
    fs::create_dir_all(&dir_plugin).expect("create dir plugin");
    fs::write(
        dir_plugin.join("helper.js"),
        r#"export function fmtCount(n) { return `动态项(${n})`; }"#,
    )
    .expect("write helper");
    fs::write(
        dir_plugin.join("index.js"),
        r#"
import { fmtCount } from "./helper.js";

export default {
  apiVersion: 1,
  id: "dev-kit",
  actions: [
    {
      id: "static-text",
      label: { default: "Static Text", "zh-CN": "静态文本" },
      placement: "top_level",
      when: { mimeTypes: ["text/plain"] },
      async run(ctx, api) {
        const confirmed = await api.ui.confirm({ title: "确认", message: "继续？" });
        if (!confirmed) return;
        const name = await api.ui.prompt({ title: "输出文件名" });
        if (!name) return;
        const out = api.path.join(ctx.currentDir, name);
        const execRes = await api.task.exec(["sh", "-c", "printf 'from-exec'"]);
        api.task.setProgress(1, 1, "done");
        await api.fs.writeText(out, execRes.stdout);
        await api.clipboard.writeText(execRes.stdout);
        await api.files.tags.add(out, ["generated"]);
        await api.files.select([out]);
        api.ui.notify({ default: "Done", "zh-CN": "完成" }, { level: "success", desktop: true });
      },
    },
    {
      id: "fn-when-action",
      label: (ctx) => fmtCount(ctx.items.length),
      placement: "top_level",
      async when(ctx, probe) {
        if (ctx.surface !== "selection") return false;
        const pkg = await probe.fs.findUp(ctx.currentDir, "package.json", { maxDepth: 3 });
        return pkg !== null && probe.mime.isSubclass(ctx.items[0].mime, "text/plain");
      },
      async run() {},
    },
  ],
  providers: [
    {
      id: "npm-scripts",
      placement: "top_level",
      when: (ctx) => ctx.currentDir !== null,
      async resolve(ctx, probe) {
        const pkgPath = await probe.fs.findUp(ctx.currentDir, "package.json", { maxDepth: 4 });
        if (!pkgPath) return null;
        const pkg = JSON.parse(await probe.fs.readText(pkgPath));
        const projectDir = probe.path.dirname(pkgPath);
        return [
          {
            type: "submenu",
            id: "scripts",
            label: "NPM Scripts",
            icon: "play",
            items: Object.keys(pkg.scripts).map((script) => ({
              id: `run-${script}`,
              label: script,
              async run(_ctx, api) {
                await api.ui.terminal(["npm", "run", script], {
                  title: `npm ${script}`,
                  cwd: projectDir,
                  closeOnExit: "on_success",
                });
              },
            })),
          },
        ];
      },
    },
  ],
};
"#,
    )
    .expect("write index.js");

    let supervisor = Supervisor::new(false).expect("supervisor");
    let scope = supervisor.scope();
    let mime_db = Arc::new(MimeDatabase::from_xdg());
    let dirs = PluginSearchDirs {
        plugin_dirs: vec![(plugins_dir, true)],
    };
    let work_dir_clone = work_dir.clone();
    let nested_dir_clone = nested_dir.clone();
    supervisor
        .block_on_named("JS plugin round-trip test", async move {
            let catalog =
                load_plugins_from_dirs(&dirs, PluginRuntimeConfig::default(), &scope).await;
            assert!(
                catalog.diagnostics.is_empty(),
                "unexpected plugin diagnostics: {:?}",
                catalog.diagnostics
            );
            assert_eq!(catalog.plugins.len(), 1);

            let ctx = sample_selection_ctx(&nested_dir_clone, "main.txt", "text/plain");

            // 1. Static matching runs zero JS and finds the declarative static action.
            let static_menu = catalog.collect_static_menu(&ctx, &mime_db);
            assert_eq!(static_menu.top_level.len(), 1);
            let static_handle = match &static_menu.top_level[0] {
                ResolvedPluginNode::Item { label, handle, .. } => {
                    assert_eq!(label, "静态文本");
                    handle.clone()
                }
                other => panic!("expected static item, got {other:?}"),
            };

            // 2. Dynamic probing evaluates async `when(ctx, probe)`, function `label(ctx)`, and `providers`.
            assert!(catalog.needs_js_probe(&ctx, &mime_db));
            let dynamic_menu = catalog
                .probe_dynamic_menu(&ctx, Arc::clone(&mime_db), &scope, CancellationToken::new())
                .await;
            assert_eq!(dynamic_menu.top_level.len(), 2);

            let labels: Vec<&str> = dynamic_menu
                .top_level
                .iter()
                .filter_map(|n| match n {
                    ResolvedPluginNode::Item { label, .. }
                    | ResolvedPluginNode::Submenu { label, .. } => Some(label.as_str()),
                    ResolvedPluginNode::Separator => None,
                })
                .collect();
            assert!(labels.contains(&"动态项(1)"), "got labels: {labels:?}");
            assert!(labels.contains(&"NPM Scripts"), "got labels: {labels:?}");

            // 3. Execute static action and verify full Host API round-trip.
            let host = MockHost::new(scope.clone());
            execute_plugin_action(
                static_handle,
                ctx.clone(),
                Arc::clone(&mime_db),
                host.clone(),
                CancellationToken::new(),
            )
            .await
            .expect("static action succeeds");

            let expected_out = nested_dir_clone.join("renamed.txt");
            assert_eq!(
                fs::read_to_string(&expected_out).expect("output file"),
                "from-exec"
            );
            {
                let st = host.state.lock().expect("lock");
                assert_eq!(st.clipboard_text.as_deref(), Some("from-exec"));
                assert_eq!(st.tags, vec!["generated".to_owned()]);
                assert_eq!(st.selected, vec![vec![expected_out]]);
                assert_eq!(
                    st.notifications,
                    vec![("完成".to_owned(), NotifyLevel::Success, true)]
                );
            }

            // 4. Execute dynamic provider item (verifying lexical closure + detached ProbeSession).
            let dynamic_handle = dynamic_menu
                .top_level
                .iter()
                .find_map(|node| match node {
                    ResolvedPluginNode::Submenu {
                        label, children, ..
                    } if label == "NPM Scripts" => children.iter().find_map(|child| match child {
                        ResolvedPluginNode::Item { label, handle, .. } if label == "build" => {
                            Some(handle.clone())
                        }
                        _ => None,
                    }),
                    _ => None,
                })
                .expect("build provider item");

            execute_plugin_action(
                dynamic_handle,
                ctx.clone(),
                Arc::clone(&mime_db),
                host.clone(),
                CancellationToken::new(),
            )
            .await
            .expect("dynamic provider item succeeds");

            {
                let st = host.state.lock().expect("lock");
                assert_eq!(st.terminals.len(), 1);
                assert_eq!(st.terminals[0].title, "npm build");
                assert_eq!(st.terminals[0].cwd, work_dir_clone);
            }

            // Next right-click probe still works immediately after ProbeSession was detached.
            let second_probe = catalog
                .probe_dynamic_menu(&ctx, Arc::clone(&mime_db), &scope, CancellationToken::new())
                .await;
            assert_eq!(second_probe.top_level.len(), 2);
        })
        .expect("block_on");
    supervisor.shutdown();
}

#[test]
fn sandbox_rejects_import_escape_world_writable_infinite_loop_and_oom() {
    let temp = tempfile::tempdir().expect("tempdir");
    let plugins_dir = temp.path().join("plugins");
    let work_dir = temp.path().join("work");
    fs::create_dir_all(&plugins_dir).expect("create plugins");
    fs::create_dir_all(&work_dir).expect("create work");

    // 1. Directory plugin trying to escape with `../secret.js` must fail cleanly.
    fs::write(temp.path().join("secret.js"), "export const x = 1;").expect("write secret");
    let escape_dir = plugins_dir.join("escape");
    fs::create_dir_all(&escape_dir).expect("create escape");
    fs::write(
        escape_dir.join("index.js"),
        r#"import { x } from "../../secret.js"; export default { apiVersion: 1, actions: [] };"#,
    )
    .expect("write escape index");

    // 2. World-writable plugin file must be ignored with diagnostic.
    let ww = plugins_dir.join("unsafe.js");
    fs::write(&ww, "export default { apiVersion: 1, actions: [] };").expect("write unsafe");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&ww, fs::Permissions::from_mode(0o666)).expect("chmod 666");
    }

    // 3. Plugin with infinite loop in `when`, OOM allocation in `run`, and cancellable `exec`.
    fs::write(
        plugins_dir.join("misbehaving.js"),
        r#"
export default {
  apiVersion: 1,
  id: "misbehaving",
  actions: [
    {
      id: "hang-probe",
      label: "Hang",
      when() { while (true) {} },
      run() {},
    },
    {
      id: "oom-run",
      label: "OOM",
      placement: "top_level",
      when: { schemes: ["file"] },
      run() {
        const chunks = [];
        while (true) { chunks.push("x".repeat(1024 * 1024)); }
      },
    },
    {
      id: "slow-exec",
      label: "SlowExec",
      placement: "top_level",
      when: { schemes: ["file"] },
      async run(_ctx, api) {
        api.task.onAbort(() => api.ui.notify("aborted"));
        await api.task.exec(["sh", "-c", "echo exec-started; exec sleep 10"]);
      },
    },
    {
      id: "floating-reject",
      label: "FloatingReject",
      placement: "top_level",
      when: { schemes: ["file"] },
      run() {
        Promise.reject(new Error("forgot await"));
      },
    },
  ],
};
"#,
    )
    .expect("write misbehaving");

    let supervisor = Supervisor::new(false).expect("supervisor");
    let scope = supervisor.scope();
    let config = PluginRuntimeConfig {
        grace_window: Duration::from_millis(16),
        resolve_timeout: Duration::from_millis(60),
        memory_limit_bytes: 8 * 1024 * 1024,
        max_stack_bytes: 256 * 1024,
    };
    supervisor
        .block_on_named("JS plugin sandbox test", async move {
            let catalog = load_plugins_from_dirs(
                &PluginSearchDirs {
                    plugin_dirs: vec![(plugins_dir, true)],
                },
                config,
                &scope,
            )
            .await;

            // `escape` and `unsafe` rejected with diagnostics; `misbehaving` loaded cleanly.
            assert_eq!(catalog.plugins.len(), 1);
            assert_eq!(catalog.plugins[0].id, "misbehaving");
            #[cfg(unix)]
            assert!(
                catalog.diagnostics.len() >= 2,
                "expected escape + world-writable diagnostics, got {:?}",
                catalog.diagnostics
            );

            let ctx = sample_selection_ctx(&work_dir, "a.txt", "text/plain");
            let mime_db = Arc::new(MimeDatabase::from_xdg());

            // Infinite loop in `when()` must abort promptly within resolve_timeout and surface a
            // probe error instead of silently hiding the action.
            let started = std::time::Instant::now();
            let probed = catalog
                .probe_dynamic_menu(&ctx, Arc::clone(&mime_db), &scope, CancellationToken::new())
                .await;
            assert!(probed.is_empty());
            assert!(
                probed.errors.iter().any(|e| e.contains("timed out")),
                "expected probe timeout error, got {:?}",
                probed.errors
            );
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "infinite loop probe took too long: {:?}",
                started.elapsed()
            );

            let static_menu = catalog.collect_static_menu(&ctx, &mime_db);
            let oom_handle = static_menu
                .top_level
                .iter()
                .find_map(|node| match node {
                    ResolvedPluginNode::Item { label, handle, .. } if label == "OOM" => {
                        Some(handle.clone())
                    }
                    _ => None,
                })
                .expect("OOM item");
            let slow_handle = static_menu
                .top_level
                .iter()
                .find_map(|node| match node {
                    ResolvedPluginNode::Item { label, handle, .. } if label == "SlowExec" => {
                        Some(handle.clone())
                    }
                    _ => None,
                })
                .expect("SlowExec item");
            let floating_handle = static_menu
                .top_level
                .iter()
                .find_map(|node| match node {
                    ResolvedPluginNode::Item { label, handle, .. } if label == "FloatingReject" => {
                        Some(handle.clone())
                    }
                    _ => None,
                })
                .expect("FloatingReject item");

            // OOM inside `run()` must fail cleanly with an error instead of crashing the host.
            let host = MockHost::new(scope.clone());
            let err = execute_plugin_action(
                oom_handle,
                ctx.clone(),
                Arc::clone(&mime_db),
                host.clone(),
                CancellationToken::new(),
            )
            .await
            .expect_err("OOM action must return an error");
            assert!(!err.is_empty(), "OOM error should contain diagnostic text");

            // Un-awaited rejected promises inside `run()` must be captured and surfaced as errors.
            let floating_err = execute_plugin_action(
                floating_handle,
                ctx.clone(),
                Arc::clone(&mime_db),
                host.clone(),
                CancellationToken::new(),
            )
            .await
            .expect_err("unhandled promise rejection must return an error");
            assert!(
                floating_err.contains("forgot await"),
                "expected unhandled rejection message, got: {floating_err}"
            );

            // Cancelling an in-flight `api.task.exec(...)` must terminate promptly and
            // run registered `onAbort` callbacks cleanly without surfacing an error.
            let mut detail_rx = host.detail_tx.subscribe();
            let cancel = CancellationToken::new();
            let cancel_trigger = cancel.clone();
            let canceller = scope.spawn_named("cancel-slow-exec", async move {
                let seen = tokio::time::timeout(
                    Duration::from_secs(5),
                    detail_rx.wait_for(|detail| detail.as_deref() == Some("exec-started")),
                )
                .await
                .is_ok_and(|res| res.is_ok());
                cancel_trigger.cancel();
                seen
            });
            let exec_started = std::time::Instant::now();
            execute_plugin_action(slow_handle, ctx, mime_db, host.clone(), cancel)
                .await
                .expect("cancelled action should resolve cleanly");
            assert!(
                canceller.await.expect("join cancel-slow-exec"),
                "expected exec-started detail before cancellation"
            );
            assert!(
                exec_started.elapsed() < Duration::from_secs(2),
                "cancelled exec took too long: {:?}",
                exec_started.elapsed()
            );
            let st = host.state.lock().expect("lock");
            assert!(
                st.notifications.iter().any(|(msg, _, _)| msg == "aborted"),
                "expected onAbort callback notification, got {:?}",
                st.notifications
            );
        })
        .expect("block_on");
    supervisor.shutdown();
}
