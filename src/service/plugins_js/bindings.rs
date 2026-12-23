//! QuickJS bindings for `ActionContext`, `ProbeApi`, `ActionApi`, and JS-to-Rust schema helpers.

use std::{
    cell::RefCell,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};

use rquickjs::{
    Array, Ctx, Error as JsError, Exception, Function, IntoJs, Object, Result as JsResult,
    TypedArray, Value,
    function::{Async, Opt, Rest},
};
use serde_json::{Map as JsonMap, Number as JsonNumber, Value as JsonValue};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::{
    i18n::LocalizedText,
    service::{
        context_actions::{
            BackgroundCommand, CloseOnExit, EntryKindFilter, IconSpec, TargetSurface,
            model::{RawIcon, parse_icon},
            run_background_command,
        },
        desktop::mime::MimeDatabase,
        task_manager::Scope,
    },
};

use super::{
    host::{ConfirmRequest, NotifyLevel, PluginHost, PromptRequest, TerminalRequest},
    model::{PluginContext, PluginTargetItem},
};

const DEFAULT_READ_TEXT_BYTES: usize = 64 * 1024;
const MAX_READ_TEXT_BYTES: usize = 256 * 1024;
const MAX_READ_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_READ_DIR_LIMIT: usize = 128;
const MAX_READ_DIR_LIMIT: usize = 512;
const DEFAULT_FIND_UP_DEPTH: usize = 8;
const MAX_FIND_UP_DEPTH: usize = 32;
const MAX_JSON_DEPTH: usize = 16;

/// Await `value` if it is a JS `Promise`, otherwise return it directly.
pub(crate) async fn await_if_promise<'js>(value: Value<'js>) -> JsResult<Value<'js>> {
    if let Some(promise) = value.as_promise().cloned() {
        promise.into_future::<Value<'js>>().await
    } else {
        Ok(value)
    }
}

/// Throw a JS `Error` with `message` and return `Err(JsError::Exception)`.
pub(crate) fn throw_js_error<'js, T>(ctx: &Ctx<'js>, message: impl AsRef<str>) -> JsResult<T> {
    Err(Exception::throw_message(ctx, message.as_ref()))
}

/// Format a QuickJS error (capturing any pending JS exception message & stack) into readable text.
pub(crate) fn format_js_error<'js>(ctx: &Ctx<'js>, err: JsError) -> String {
    match err {
        JsError::Exception => format_caught_value(ctx, ctx.catch()),
        other => other.to_string(),
    }
}

/// Format an already caught QuickJS exception/value into a concise diagnostic string.
pub(crate) fn format_caught_value<'js>(_ctx: &Ctx<'js>, caught: Value<'js>) -> String {
    if let Some(exc) = caught.as_exception() {
        let msg = exc
            .message()
            .unwrap_or_else(|| "JavaScript exception".to_owned());
        if let Some(stack) = exc.stack()
            && let Some(first_frame) = stack.lines().find(|line| !line.trim().is_empty())
        {
            return format!("{msg} ({})", first_frame.trim());
        }
        return msg;
    }
    if let Some(s) = caught.as_string()
        && let Ok(text) = s.to_string()
    {
        return text;
    }
    format!("{caught:?}")
}

/// Convert a JS value into a bounded `serde_json::Value` for declarative manifest validation.
pub(crate) fn js_to_json<'js>(val: &Value<'js>, depth: usize) -> Result<JsonValue, String> {
    if depth > MAX_JSON_DEPTH {
        return Err("value exceeds maximum nesting depth".to_owned());
    }
    if val.is_null() || val.is_undefined() {
        return Ok(JsonValue::Null);
    }
    if let Some(b) = val.as_bool() {
        return Ok(JsonValue::Bool(b));
    }
    if let Some(i) = val.as_int() {
        return Ok(JsonValue::Number(JsonNumber::from(i)));
    }
    if let Some(f) = val.as_float() {
        if f.fract() == 0.0 && f >= i64::MIN as f64 && f <= i64::MAX as f64 {
            return Ok(JsonValue::Number(JsonNumber::from(f as i64)));
        }
        return Ok(JsonNumber::from_f64(f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null));
    }
    if let Some(s) = val.as_string() {
        let text = s
            .to_string()
            .map_err(|err| format!("invalid JS string: {err}"))?;
        return Ok(JsonValue::String(text));
    }
    if let Some(arr) = val.as_array() {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr.iter::<Value<'js>>() {
            let item = item.map_err(|err| format!("invalid array element: {err}"))?;
            out.push(js_to_json(&item, depth + 1)?);
        }
        return Ok(JsonValue::Array(out));
    }
    if let Some(obj) = val.as_object() {
        if obj.is_function() {
            return Err("unexpected function where declarative value was expected".to_owned());
        }
        let mut map = JsonMap::new();
        for prop in obj.props::<String, Value<'js>>() {
            let (key, value) = prop.map_err(|err| format!("invalid object property: {err}"))?;
            if value.is_undefined() {
                continue;
            }
            map.insert(key, js_to_json(&value, depth + 1)?);
        }
        return Ok(JsonValue::Object(map));
    }
    Err("unsupported JavaScript value type".to_owned())
}

/// Parse a JS `LocalizedText` (`string | { default?: string, [locale]: string }`).
pub(crate) fn parse_localized_text<'js>(val: &Value<'js>) -> Result<LocalizedText, String> {
    let json = js_to_json(val, 0)?;
    serde_json::from_value::<LocalizedText>(json)
        .map_err(|err| format!("invalid localized text: {err}"))
}

/// Parse a JS `IconSpec` (`string | { builtin } | { theme, fallback? } | { path, fallback? }`).
pub(crate) fn parse_icon_value<'js>(val: &Value<'js>) -> Result<Option<IconSpec>, String> {
    if val.is_null() || val.is_undefined() {
        return Ok(None);
    }
    let json = js_to_json(val, 0)?;
    let raw: RawIcon =
        serde_json::from_value(json).map_err(|err| format!("invalid icon spec: {err}"))?;
    parse_icon(raw).map(Some)
}

/// Resolve a JS `LocalizedText` directly against `locales`.
fn resolve_js_localized<'js>(
    val: &Value<'js>,
    locales: &[String],
) -> Result<Option<String>, String> {
    if val.is_null() || val.is_undefined() {
        return Ok(None);
    }
    let text = parse_localized_text(val)?;
    Ok(text.resolve(locales))
}

/// Wraps `Option<T>` so `None` serializes to JavaScript `null` (matching `T | null` in
/// `gds-files.d.ts`) rather than `rquickjs`'s default `undefined`.
struct JsNullable<T>(Option<T>);

impl<'js, T: IntoJs<'js>> IntoJs<'js> for JsNullable<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> JsResult<Value<'js>> {
        match self.0 {
            Some(value) => value.into_js(ctx),
            None => Ok(Value::new_null(ctx.clone())),
        }
    }
}

/// Build the immutable JS `ActionContext` object passed to `when`, `resolve`, and `run`.
pub(crate) fn build_context_object<'js>(
    ctx: &Ctx<'js>,
    snap: &PluginContext,
) -> JsResult<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    let surface = match snap.surface {
        TargetSurface::Background => "background",
        TargetSurface::Selection | TargetSurface::Both => "selection",
    };
    obj.set("surface", surface)?;
    obj.set(
        "currentDir",
        JsNullable(
            snap.current_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
        ),
    )?;
    obj.set("currentDirUri", JsNullable(snap.current_dir_uri.clone()))?;
    obj.set("currentDirScheme", snap.current_dir_scheme.clone())?;
    obj.set(
        "homeDir",
        JsNullable(
            snap.home_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
        ),
    )?;
    obj.set("locale", snap.locale.clone())?;

    let items = Array::new(ctx.clone())?;
    for (idx, item) in snap.items.iter().enumerate() {
        items.set(idx, build_target_item_object(ctx, item)?)?;
    }
    obj.set("items", items)?;
    Ok(obj)
}

fn build_target_item_object<'js>(ctx: &Ctx<'js>, item: &PluginTargetItem) -> JsResult<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    let name = item.file_name.to_string_lossy().into_owned();
    let name_path = Path::new(&name);
    let stem = name_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&name)
        .to_owned();
    let ext = name_path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let kind = match item.kind {
        EntryKindFilter::File => "file",
        EntryKindFilter::Directory => "directory",
        EntryKindFilter::Symlink => "symlink",
        EntryKindFilter::Any => "other",
    };

    obj.set(
        "path",
        JsNullable(item.path.as_ref().map(|p| p.to_string_lossy().into_owned())),
    )?;
    obj.set("uri", item.uri.clone())?;
    obj.set("scheme", item.scheme.clone())?;
    obj.set("name", name)?;
    obj.set("stem", stem)?;
    obj.set("ext", ext)?;
    obj.set(
        "parentDir",
        JsNullable(
            item.parent_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
        ),
    )?;
    obj.set("kind", kind)?;
    obj.set("mime", item.mime.clone())?;
    obj.set("size", JsNullable(item.size.map(|s| s as f64)))?;
    obj.set(
        "modifiedMs",
        JsNullable(item.modified_ms.map(|ms| ms as f64)),
    )?;

    let caps = Object::new(ctx.clone())?;
    caps.set("readable", item.capabilities.readable)?;
    caps.set("writable", item.capabilities.writable)?;
    caps.set("executable", item.capabilities.executable)?;
    caps.set("owner", item.capabilities.owner)?;
    caps.set("local", item.capabilities.local)?;
    obj.set("capabilities", caps)?;
    Ok(obj)
}

/// Build the read-only bounded `ProbeApi` (`fs`, `mime`, `env`, `path`, `i18n`).
pub(crate) fn build_probe_object<'js>(
    ctx: &Ctx<'js>,
    scope: Scope,
    mime_db: Arc<MimeDatabase>,
    locales: Arc<Vec<String>>,
    cancel: CancellationToken,
) -> JsResult<Object<'js>> {
    let probe = Object::new(ctx.clone())?;
    probe.set(
        "fs",
        build_readonly_fs_object(ctx, scope.clone(), cancel.clone())?,
    )?;
    probe.set("mime", build_mime_object(ctx, mime_db)?)?;
    probe.set("env", build_env_object(ctx, scope, cancel)?)?;
    probe.set("path", build_path_object(ctx)?)?;
    probe.set("i18n", build_i18n_object(ctx, locales)?)?;
    Ok(probe)
}

/// Shared abort state for `api.task.aborted` and `api.task.onAbort(cb)` scoped to `'js`.
pub(crate) struct TaskAbortHandle<'js> {
    aborted: Arc<AtomicBool>,
    callbacks: Rc<RefCell<Vec<Function<'js>>>>,
}

impl<'js> TaskAbortHandle<'js> {
    pub(crate) fn new(aborted: Arc<AtomicBool>) -> Self {
        Self {
            aborted,
            callbacks: Rc::new(RefCell::new(Vec::new())),
        }
    }

    pub(crate) fn fire_callbacks(&self) {
        let cbs = std::mem::take(&mut *self.callbacks.borrow_mut());
        for func in cbs {
            let _ = func.call::<_, ()>(());
        }
    }
}

/// Build the full `ActionApi` (`ui`, `task`, `files`, `fs`, `clipboard`, `log`, `path`, `env`,
/// `mime`, `i18n`) exposed to `run(ctx, api)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_action_api_object<'js>(
    ctx: &Ctx<'js>,
    plugin_id: Arc<str>,
    snap: &PluginContext,
    host: Arc<dyn PluginHost>,
    mime_db: Arc<MimeDatabase>,
    locales: Arc<Vec<String>>,
    cancel: CancellationToken,
    abort_handle: Rc<TaskAbortHandle<'js>>,
) -> JsResult<Object<'js>> {
    let scope = host.scope();
    let api = Object::new(ctx.clone())?;
    api.set(
        "ui",
        build_ui_object(
            ctx,
            snap,
            Arc::clone(&host),
            Arc::clone(&locales),
            cancel.clone(),
        )?,
    )?;
    api.set(
        "task",
        build_task_object(
            ctx,
            snap,
            Arc::clone(&host),
            Arc::clone(&locales),
            cancel.clone(),
            abort_handle,
        )?,
    )?;
    api.set("files", build_files_object(ctx, Arc::clone(&host))?)?;
    api.set(
        "fs",
        build_full_fs_object(ctx, scope.clone(), cancel.clone())?,
    )?;
    api.set("clipboard", build_clipboard_object(ctx, host)?)?;
    api.set("log", build_log_object(ctx, plugin_id)?)?;
    api.set("mime", build_mime_object(ctx, mime_db)?)?;
    api.set("env", build_env_object(ctx, scope, cancel)?)?;
    api.set("path", build_path_object(ctx)?)?;
    api.set("i18n", build_i18n_object(ctx, locales)?)?;
    Ok(api)
}

fn build_mime_object<'js>(ctx: &Ctx<'js>, mime_db: Arc<MimeDatabase>) -> JsResult<Object<'js>> {
    let mime = Object::new(ctx.clone())?;
    let is_subclass = Function::new(ctx.clone(), move |child: String, parent: String| -> bool {
        match parent.trim() {
            "*" | "*/*" | "all/all" => true,
            "all/allfiles" => child.trim() != "inode/directory",
            other => mime_db.is_subclass(child.trim(), other),
        }
    })?;
    mime.set("isSubclass", is_subclass)?;
    Ok(mime)
}

fn build_i18n_object<'js>(ctx: &Ctx<'js>, locales: Arc<Vec<String>>) -> JsResult<Object<'js>> {
    let i18n = Object::new(ctx.clone())?;
    let resolve = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, value: Value<'js>| -> JsResult<String> {
            match resolve_js_localized(&value, &locales) {
                Ok(text) => Ok(text.unwrap_or_default()),
                Err(msg) => throw_js_error(&ctx, msg),
            }
        },
    )?;
    i18n.set("resolve", resolve)?;
    Ok(i18n)
}

fn build_env_object<'js>(
    ctx: &Ctx<'js>,
    scope: Scope,
    cancel: CancellationToken,
) -> JsResult<Object<'js>> {
    let env = Object::new(ctx.clone())?;

    let get_fn = Function::new(ctx.clone(), |name: String| -> JsNullable<String> {
        JsNullable(std::env::var(name).ok())
    })?;
    env.set("get", get_fn)?;

    let which_fn = Function::new(
        ctx.clone(),
        Async(move |program: String| {
            let scope = scope.clone();
            let cancel = cancel.clone();
            async move {
                if cancel.is_cancelled() || program.trim().is_empty() {
                    return Ok::<JsNullable<String>, JsError>(JsNullable(None));
                }
                let lookup = scope.spawn_blocking_named("Plugin env.which", move || {
                    which::which(&program)
                        .ok()
                        .map(|p| p.to_string_lossy().into_owned())
                });
                let found = tokio::select! {
                    () = cancel.cancelled() => None,
                    res = lookup => res.ok().flatten(),
                };
                Ok(JsNullable(found))
            }
        }),
    )?;
    env.set("which", which_fn)?;
    Ok(env)
}

fn build_path_object<'js>(ctx: &Ctx<'js>) -> JsResult<Object<'js>> {
    let path_obj = Object::new(ctx.clone())?;

    let join = Function::new(ctx.clone(), |Rest(parts): Rest<String>| -> String {
        let mut buf = PathBuf::new();
        for part in parts {
            buf.push(part);
        }
        buf.to_string_lossy().into_owned()
    })?;
    let dirname = Function::new(ctx.clone(), |raw: String| -> String {
        Path::new(&raw)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    })?;
    let basename = Function::new(ctx.clone(), |raw: String| -> String {
        Path::new(&raw)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    })?;
    let extname = Function::new(ctx.clone(), |raw: String| -> String {
        Path::new(&raw)
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default()
    })?;
    let stem = Function::new(ctx.clone(), |raw: String| -> String {
        Path::new(&raw)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    })?;
    let relative = Function::new(ctx.clone(), |from: String, to: String| -> String {
        relative_path_lexical(Path::new(&from), Path::new(&to))
            .to_string_lossy()
            .into_owned()
    })?;
    let is_abs = Function::new(ctx.clone(), |raw: String| -> bool {
        Path::new(&raw).is_absolute()
    })?;

    path_obj.set("join", join)?;
    path_obj.set("dirname", dirname)?;
    path_obj.set("basename", basename)?;
    path_obj.set("extname", extname)?;
    path_obj.set("stem", stem)?;
    path_obj.set("relative", relative)?;
    path_obj.set("isAbsolute", is_abs)?;
    Ok(path_obj)
}

fn relative_path_lexical(from: &Path, to: &Path) -> PathBuf {
    let from_parts: Vec<_> = from.components().collect();
    let to_parts: Vec<_> = to.components().collect();
    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0 {
        return to.to_path_buf();
    }
    let mut out = PathBuf::new();
    for _ in common..from_parts.len() {
        out.push("..");
    }
    for part in &to_parts[common..] {
        out.push(part.as_os_str());
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn build_readonly_fs_object<'js>(
    ctx: &Ctx<'js>,
    scope: Scope,
    cancel: CancellationToken,
) -> JsResult<Object<'js>> {
    let fs_obj = Object::new(ctx.clone())?;
    install_readonly_fs_methods(ctx, &fs_obj, scope, cancel)?;
    Ok(fs_obj)
}

fn build_full_fs_object<'js>(
    ctx: &Ctx<'js>,
    scope: Scope,
    cancel: CancellationToken,
) -> JsResult<Object<'js>> {
    let fs_obj = Object::new(ctx.clone())?;
    install_readonly_fs_methods(ctx, &fs_obj, scope.clone(), cancel.clone())?;

    // readBytes(path, { maxBytes? }) -> Promise<Uint8Array | null>
    {
        let scope = scope.clone();
        let cancel = cancel.clone();
        let read_bytes = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String, opts: Opt<Object<'js>>| {
                let scope = scope.clone();
                let cancel = cancel.clone();
                let max_bytes = opts
                    .0
                    .and_then(|o| o.get::<_, Option<usize>>("maxBytes").ok().flatten())
                    .unwrap_or(MAX_READ_BYTES)
                    .min(MAX_READ_BYTES);
                async move {
                    if cancel.is_cancelled() {
                        return Ok::<JsNullable<TypedArray<'js, u8>>, JsError>(JsNullable(None));
                    }
                    let path_buf = PathBuf::from(path);
                    let task = scope.spawn_blocking_named("Plugin fs.readBytes", move || {
                        read_bounded_bytes(&path_buf, max_bytes)
                    });
                    let bytes = tokio::select! {
                        () = cancel.cancelled() => {
                            return Ok::<JsNullable<TypedArray<'js, u8>>, JsError>(JsNullable(None));
                        }
                        res = task => res.ok().flatten(),
                    };
                    match bytes {
                        Some(data) => Ok(JsNullable(Some(TypedArray::<u8>::new(ctx, data)?))),
                        None => Ok(JsNullable(None)),
                    }
                }
            }),
        )?;
        fs_obj.set("readBytes", read_bytes)?;
    }

    // writeText(path, text, { overwrite?: false }) -> Promise<void>
    {
        let scope = scope.clone();
        let cancel = cancel.clone();
        let write_text = Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, path: String, text: String, opts: Opt<Object<'js>>| {
                    let scope = scope.clone();
                    let cancel = cancel.clone();
                    let overwrite = opts
                        .0
                        .and_then(|o| o.get::<_, Option<bool>>("overwrite").ok().flatten())
                        .unwrap_or(false);
                    async move {
                        if cancel.is_cancelled() {
                            return throw_js_error(&ctx, "operation cancelled");
                        }
                        let path_buf = PathBuf::from(path);
                        let bytes = text.into_bytes();
                        let task = scope.spawn_blocking_named("Plugin fs.writeText", move || {
                            write_checked_bytes(&path_buf, &bytes, overwrite)
                        });
                        match task.await {
                            Ok(Ok(())) => Ok(()),
                            Ok(Err(msg)) => throw_js_error(&ctx, msg),
                            Err(err) => throw_js_error(&ctx, err.to_string()),
                        }
                    }
                },
            ),
        )?;
        fs_obj.set("writeText", write_text)?;
    }

    // writeBytes(path, Uint8Array, { overwrite?: false }) -> Promise<void>
    {
        let scope = scope.clone();
        let cancel = cancel.clone();
        let write_bytes = Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>,
                      path: String,
                      data: TypedArray<'js, u8>,
                      opts: Opt<Object<'js>>| {
                    let scope = scope.clone();
                    let cancel = cancel.clone();
                    // SAFETY: No JavaScript executes while the returned slice is borrowed; the
                    // bytes are immediately copied into an owned `Vec<u8>` before awaiting.
                    let bytes = unsafe { data.as_bytes() }.map(<[u8]>::to_vec);
                    let overwrite = opts
                        .0
                        .and_then(|o| o.get::<_, Option<bool>>("overwrite").ok().flatten())
                        .unwrap_or(false);
                    async move {
                        if cancel.is_cancelled() {
                            return throw_js_error(&ctx, "operation cancelled");
                        }
                        let Some(bytes) = bytes else {
                            return throw_js_error(&ctx, "detached Uint8Array buffer");
                        };
                        let path_buf = PathBuf::from(path);
                        let task = scope.spawn_blocking_named("Plugin fs.writeBytes", move || {
                            write_checked_bytes(&path_buf, &bytes, overwrite)
                        });
                        match task.await {
                            Ok(Ok(())) => Ok(()),
                            Ok(Err(msg)) => throw_js_error(&ctx, msg),
                            Err(err) => throw_js_error(&ctx, err.to_string()),
                        }
                    }
                },
            ),
        )?;
        fs_obj.set("writeBytes", write_bytes)?;
    }

    // mkdir(path, { recursive?: true }) -> Promise<void>
    {
        let mkdir = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String, opts: Opt<Object<'js>>| {
                let scope = scope.clone();
                let cancel = cancel.clone();
                let recursive = opts
                    .0
                    .and_then(|o| o.get::<_, Option<bool>>("recursive").ok().flatten())
                    .unwrap_or(true);
                async move {
                    if cancel.is_cancelled() {
                        return throw_js_error(&ctx, "operation cancelled");
                    }
                    let path_buf = PathBuf::from(path);
                    let task = scope.spawn_blocking_named("Plugin fs.mkdir", move || {
                        if recursive {
                            fs::create_dir_all(&path_buf)
                        } else {
                            fs::create_dir(&path_buf)
                        }
                        .map_err(|err| format!("mkdir failed: {err}"))
                    });
                    match task.await {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(msg)) => throw_js_error(&ctx, msg),
                        Err(err) => throw_js_error(&ctx, err.to_string()),
                    }
                }
            }),
        )?;
        fs_obj.set("mkdir", mkdir)?;
    }

    Ok(fs_obj)
}

fn install_readonly_fs_methods<'js>(
    ctx: &Ctx<'js>,
    fs_obj: &Object<'js>,
    scope: Scope,
    cancel: CancellationToken,
) -> JsResult<()> {
    // exists(path) -> Promise<boolean>
    {
        let scope = scope.clone();
        let cancel = cancel.clone();
        let exists = Function::new(
            ctx.clone(),
            Async(move |path: String| {
                let scope = scope.clone();
                let cancel = cancel.clone();
                async move {
                    if cancel.is_cancelled() {
                        return Ok::<bool, JsError>(false);
                    }
                    let task = scope.spawn_blocking_named("Plugin fs.exists", move || {
                        Path::new(&path).exists()
                    });
                    let found = tokio::select! {
                        () = cancel.cancelled() => false,
                        res = task => res.unwrap_or(false),
                    };
                    Ok(found)
                }
            }),
        )?;
        fs_obj.set("exists", exists)?;
    }

    // stat(path) -> Promise<FileStat | null>
    {
        let scope = scope.clone();
        let cancel = cancel.clone();
        let stat_fn = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String| {
                let scope = scope.clone();
                let cancel = cancel.clone();
                async move {
                    if cancel.is_cancelled() {
                        return Ok::<JsNullable<Object<'js>>, JsError>(JsNullable(None));
                    }
                    let task = scope.spawn_blocking_named("Plugin fs.stat", move || {
                        let meta = fs::symlink_metadata(&path).ok()?;
                        let ft = meta.file_type();
                        let kind = if ft.is_symlink() {
                            "symlink"
                        } else if ft.is_dir() {
                            "directory"
                        } else if ft.is_file() {
                            "file"
                        } else {
                            "other"
                        };
                        let modified_ms = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as f64);
                        Some((
                            kind,
                            meta.len() as f64,
                            modified_ms,
                            meta.permissions().readonly(),
                        ))
                    });
                    let info = tokio::select! {
                        () = cancel.cancelled() => None,
                        res = task => res.ok().flatten(),
                    };
                    let Some((kind, size, modified_ms, readonly)) = info else {
                        return Ok(JsNullable(None));
                    };
                    let out = Object::new(ctx)?;
                    out.set("kind", kind)?;
                    out.set("size", size)?;
                    out.set("modifiedMs", JsNullable(modified_ms))?;
                    out.set("readonly", readonly)?;
                    Ok(JsNullable(Some(out)))
                }
            }),
        )?;
        fs_obj.set("stat", stat_fn)?;
    }

    // readText(path, { maxBytes? }) -> Promise<string | null>
    {
        let scope = scope.clone();
        let cancel = cancel.clone();
        let read_text = Function::new(
            ctx.clone(),
            Async(move |path: String, opts: Opt<Object<'js>>| {
                let scope = scope.clone();
                let cancel = cancel.clone();
                let max_bytes = opts
                    .0
                    .and_then(|o| o.get::<_, Option<usize>>("maxBytes").ok().flatten())
                    .unwrap_or(DEFAULT_READ_TEXT_BYTES)
                    .min(MAX_READ_TEXT_BYTES);
                async move {
                    if cancel.is_cancelled() {
                        return Ok::<JsNullable<String>, JsError>(JsNullable(None));
                    }
                    let path_buf = PathBuf::from(path);
                    let task = scope.spawn_blocking_named("Plugin fs.readText", move || {
                        let bytes = read_bounded_bytes(&path_buf, max_bytes)?;
                        Some(String::from_utf8_lossy(&bytes).into_owned())
                    });
                    let text = tokio::select! {
                        () = cancel.cancelled() => None,
                        res = task => res.ok().flatten(),
                    };
                    Ok(JsNullable(text))
                }
            }),
        )?;
        fs_obj.set("readText", read_text)?;
    }

    // readDir(path, { limit? }) -> Promise<DirEntry[]>
    {
        let scope = scope.clone();
        let cancel = cancel.clone();
        let read_dir_fn = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String, opts: Opt<Object<'js>>| {
                let scope = scope.clone();
                let cancel = cancel.clone();
                let limit = opts
                    .0
                    .and_then(|o| o.get::<_, Option<usize>>("limit").ok().flatten())
                    .unwrap_or(DEFAULT_READ_DIR_LIMIT)
                    .min(MAX_READ_DIR_LIMIT);
                async move {
                    if cancel.is_cancelled() {
                        return Array::new(ctx);
                    }
                    let task = scope.spawn_blocking_named("Plugin fs.readDir", move || {
                        let Ok(entries) = fs::read_dir(&path) else {
                            return Vec::new();
                        };
                        let mut out = Vec::new();
                        for entry in entries.flatten().take(limit) {
                            let name = entry.file_name().to_string_lossy().into_owned();
                            let entry_path = entry.path().to_string_lossy().into_owned();
                            let kind = match entry.file_type() {
                                Ok(ft) if ft.is_symlink() => "symlink",
                                Ok(ft) if ft.is_dir() => "directory",
                                Ok(ft) if ft.is_file() => "file",
                                _ => "other",
                            };
                            out.push((name, entry_path, kind));
                        }
                        out
                    });
                    let list = tokio::select! {
                        () = cancel.cancelled() => Vec::new(),
                        res = task => res.unwrap_or_default(),
                    };
                    let arr = Array::new(ctx.clone())?;
                    for (idx, (name, entry_path, kind)) in list.into_iter().enumerate() {
                        let item = Object::new(ctx.clone())?;
                        item.set("name", name)?;
                        item.set("path", entry_path)?;
                        item.set("kind", kind)?;
                        arr.set(idx, item)?;
                    }
                    Ok(arr)
                }
            }),
        )?;
        fs_obj.set("readDir", read_dir_fn)?;
    }

    // findUp(startDir, names, { maxDepth? }) -> Promise<string | null>
    {
        let find_up = Function::new(
            ctx.clone(),
            Async(
                move |start_dir: String, names_val: Value<'js>, opts: Opt<Object<'js>>| {
                    let scope = scope.clone();
                    let cancel = cancel.clone();
                    let names: Vec<String> = if let Some(s) = names_val.as_string() {
                        s.to_string().ok().into_iter().collect()
                    } else if let Some(arr) = names_val.as_array() {
                        arr.iter::<String>().flatten().collect()
                    } else {
                        Vec::new()
                    };
                    let max_depth = opts
                        .0
                        .and_then(|o| o.get::<_, Option<usize>>("maxDepth").ok().flatten())
                        .unwrap_or(DEFAULT_FIND_UP_DEPTH)
                        .min(MAX_FIND_UP_DEPTH);
                    async move {
                        if cancel.is_cancelled() || names.is_empty() {
                            return Ok::<JsNullable<String>, JsError>(JsNullable(None));
                        }
                        let task = scope.spawn_blocking_named("Plugin fs.findUp", move || {
                            let mut cursor = Some(PathBuf::from(start_dir));
                            for _ in 0..=max_depth {
                                let Some(dir) = cursor else {
                                    break;
                                };
                                for name in &names {
                                    let candidate = dir.join(name);
                                    if candidate.exists() {
                                        return Some(candidate.to_string_lossy().into_owned());
                                    }
                                }
                                cursor = dir.parent().map(Path::to_path_buf);
                            }
                            None
                        });
                        let found = tokio::select! {
                            () = cancel.cancelled() => None,
                            res = task => res.ok().flatten(),
                        };
                        Ok(JsNullable(found))
                    }
                },
            ),
        )?;
        fs_obj.set("findUp", find_up)?;
    }

    Ok(())
}

fn read_bounded_bytes(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    crate::persistence::regular_file::read_prefix(
        path,
        max_bytes as u64,
        crate::persistence::regular_file::SymlinkPolicy::Follow,
    )
    .ok()
    .map(|read| read.contents)
}

fn write_checked_bytes(path: &Path, bytes: &[u8], overwrite: bool) -> Result<(), String> {
    if !overwrite && path.exists() {
        return Err(format!(
            "refusing to overwrite existing path {} (pass {{ overwrite: true }} to replace)",
            path.display()
        ));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| format!("cannot create parent dir: {err}"))?;
    }
    fs::write(path, bytes).map_err(|err| format!("cannot write file: {err}"))
}

fn build_ui_object<'js>(
    ctx: &Ctx<'js>,
    snap: &PluginContext,
    host: Arc<dyn PluginHost>,
    locales: Arc<Vec<String>>,
    cancel: CancellationToken,
) -> JsResult<Object<'js>> {
    let ui = Object::new(ctx.clone())?;
    let default_cwd = default_action_cwd(snap);

    // notify(message, { level?, desktop? })
    {
        let host = Arc::clone(&host);
        let locales = Arc::clone(&locales);
        let notify = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, msg_val: Value<'js>, opts: Opt<Object<'js>>| -> JsResult<()> {
                let message = match resolve_js_localized(&msg_val, &locales) {
                    Ok(Some(text)) => text,
                    Ok(None) => return Ok(()),
                    Err(err) => return throw_js_error(&ctx, err),
                };
                let (level, desktop) = match opts.0 {
                    Some(obj) => {
                        let level_str = obj.get::<_, Option<String>>("level")?.unwrap_or_default();
                        let level = match level_str.as_str() {
                            "success" => NotifyLevel::Success,
                            "warning" => NotifyLevel::Warning,
                            "error" => NotifyLevel::Error,
                            _ => NotifyLevel::Info,
                        };
                        let desktop = obj.get::<_, Option<bool>>("desktop")?.unwrap_or(false);
                        (level, desktop)
                    }
                    None => (NotifyLevel::Info, false),
                };
                host.notify(message, level, desktop);
                Ok(())
            },
        )?;
        ui.set("notify", notify)?;
    }

    // confirm({ title, message, confirmLabel?, cancelLabel?, destructive? }) -> Promise<boolean>
    {
        let host = Arc::clone(&host);
        let locales = Arc::clone(&locales);
        let cancel = cancel.clone();
        let confirm = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, opts: Object<'js>| {
                let host = Arc::clone(&host);
                let locales = Arc::clone(&locales);
                let cancel = cancel.clone();
                let parsed = parse_confirm_request(&opts, &locales);
                async move {
                    if cancel.is_cancelled() {
                        return Ok(false);
                    }
                    let req = match parsed {
                        Ok(req) => req,
                        Err(err) => return throw_js_error(&ctx, err),
                    };
                    Ok(host.confirm(req, cancel).await)
                }
            }),
        )?;
        ui.set("confirm", confirm)?;
    }

    // prompt({ title, message?, placeholder?, defaultValue?, password?, confirmLabel? }) -> Promise<string | null>
    {
        let host = Arc::clone(&host);
        let locales = Arc::clone(&locales);
        let prompt = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, opts: Object<'js>| {
                let host = Arc::clone(&host);
                let locales = Arc::clone(&locales);
                let cancel = cancel.clone();
                let parsed = parse_prompt_request(&opts, &locales);
                async move {
                    if cancel.is_cancelled() {
                        return Ok(JsNullable(None));
                    }
                    let req = match parsed {
                        Ok(req) => req,
                        Err(err) => return throw_js_error(&ctx, err),
                    };
                    Ok(JsNullable(host.prompt(req, cancel).await))
                }
            }),
        )?;
        ui.set("prompt", prompt)?;
    }

    // terminal(argv, { title?, cwd?, env?, closeOnExit? }) -> Promise<void>
    {
        let terminal = Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, argv: Vec<String>, opts: Opt<Object<'js>>| {
                    let host = Arc::clone(&host);
                    let locales = Arc::clone(&locales);
                    let fallback_cwd = default_cwd.clone();
                    let parsed =
                        parse_terminal_request(argv, opts.0.as_ref(), &locales, fallback_cwd);
                    async move {
                        let req = match parsed {
                            Ok(req) => req,
                            Err(err) => return throw_js_error(&ctx, err),
                        };
                        match host.open_terminal(req).await {
                            Ok(()) => Ok(()),
                            Err(err) => throw_js_error(&ctx, err),
                        }
                    }
                },
            ),
        )?;
        ui.set("terminal", terminal)?;
    }

    Ok(ui)
}

fn parse_confirm_request<'js>(
    opts: &Object<'js>,
    locales: &[String],
) -> Result<ConfirmRequest, String> {
    let title_val: Value<'js> = opts
        .get("title")
        .map_err(|err| format!("confirm.title: {err}"))?;
    let message_val: Value<'js> = opts
        .get("message")
        .map_err(|err| format!("confirm.message: {err}"))?;
    let title = resolve_js_localized(&title_val, locales)?
        .ok_or_else(|| "confirm requires a non-empty `title`".to_owned())?;
    let message = resolve_js_localized(&message_val, locales)?.unwrap_or_default();
    let confirm_label = opts
        .get::<_, Value<'js>>("confirmLabel")
        .ok()
        .map(|v| resolve_js_localized(&v, locales))
        .transpose()?
        .flatten();
    let cancel_label = opts
        .get::<_, Value<'js>>("cancelLabel")
        .ok()
        .map(|v| resolve_js_localized(&v, locales))
        .transpose()?
        .flatten();
    let destructive = opts
        .get::<_, Option<bool>>("destructive")
        .ok()
        .flatten()
        .unwrap_or(false);
    Ok(ConfirmRequest {
        title,
        message,
        confirm_label,
        cancel_label,
        destructive,
    })
}

fn parse_prompt_request<'js>(
    opts: &Object<'js>,
    locales: &[String],
) -> Result<PromptRequest, String> {
    let title_val: Value<'js> = opts
        .get("title")
        .map_err(|err| format!("prompt.title: {err}"))?;
    let title = resolve_js_localized(&title_val, locales)?
        .ok_or_else(|| "prompt requires a non-empty `title`".to_owned())?;
    let message = opts
        .get::<_, Value<'js>>("message")
        .ok()
        .map(|v| resolve_js_localized(&v, locales))
        .transpose()?
        .flatten();
    let placeholder = opts
        .get::<_, Value<'js>>("placeholder")
        .ok()
        .map(|v| resolve_js_localized(&v, locales))
        .transpose()?
        .flatten();
    let default_value = opts.get::<_, Option<String>>("defaultValue").ok().flatten();
    let password = opts
        .get::<_, Option<bool>>("password")
        .ok()
        .flatten()
        .unwrap_or(false);
    let confirm_label = opts
        .get::<_, Value<'js>>("confirmLabel")
        .ok()
        .map(|v| resolve_js_localized(&v, locales))
        .transpose()?
        .flatten();
    Ok(PromptRequest {
        title,
        message,
        placeholder,
        default_value,
        password,
        confirm_label,
    })
}

fn parse_terminal_request<'js>(
    argv: Vec<String>,
    opts: Option<&Object<'js>>,
    locales: &[String],
    fallback_cwd: Option<PathBuf>,
) -> Result<TerminalRequest, String> {
    let Some(first) = argv.first().filter(|s| !s.is_empty()) else {
        return Err("ui.terminal requires a non-empty argv array".to_owned());
    };
    let title = opts
        .and_then(|o| o.get::<_, Value<'js>>("title").ok())
        .map(|v| resolve_js_localized(&v, locales))
        .transpose()?
        .flatten()
        .unwrap_or_else(|| first.clone());
    let cwd = resolve_opt_cwd(opts, fallback_cwd)?;
    let env = extract_env_pairs(opts)?;
    let close_on_exit = opts
        .and_then(|o| o.get::<_, Option<String>>("closeOnExit").ok().flatten())
        .and_then(|raw| serde_json::from_value::<CloseOnExit>(JsonValue::String(raw)).ok())
        .unwrap_or_default();
    Ok(TerminalRequest {
        title,
        argv: argv.into_iter().map(OsString::from).collect(),
        cwd,
        env,
        close_on_exit,
    })
}

fn build_task_object<'js>(
    ctx: &Ctx<'js>,
    snap: &PluginContext,
    host: Arc<dyn PluginHost>,
    locales: Arc<Vec<String>>,
    cancel: CancellationToken,
    abort_handle: Rc<TaskAbortHandle<'js>>,
) -> JsResult<Object<'js>> {
    let task = Object::new(ctx.clone())?;
    let default_cwd = default_action_cwd(snap);

    // Dynamic getter `task.aborted`
    {
        let aborted = Arc::clone(&abort_handle.aborted);
        let cancel_prop = cancel.clone();
        let getter = Function::new(ctx.clone(), move || -> bool {
            aborted.load(Ordering::Relaxed) || cancel_prop.is_cancelled()
        })?;
        let define_prop: Function<'js> = ctx
            .globals()
            .get::<_, Object<'js>>("Object")?
            .get("defineProperty")?;
        let desc = Object::new(ctx.clone())?;
        desc.set("get", getter)?;
        desc.set("enumerable", true)?;
        define_prop.call::<_, ()>((task.clone(), "aborted", desc))?;
    }

    // onAbort(cb)
    {
        let handle = Rc::clone(&abort_handle);
        let cancel_cb = cancel.clone();
        let on_abort = Function::new(ctx.clone(), move |cb: Function<'js>| -> JsResult<()> {
            if handle.aborted.load(Ordering::Relaxed) || cancel_cb.is_cancelled() {
                let _ = cb.call::<_, ()>(());
                return Ok(());
            }
            handle.callbacks.borrow_mut().push(cb);
            Ok(())
        })?;
        task.set("onAbort", on_abort)?;
    }

    // setLabel(label)
    {
        let host = Arc::clone(&host);
        let locales = Arc::clone(&locales);
        let set_label = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, val: Value<'js>| -> JsResult<()> {
                match resolve_js_localized(&val, &locales) {
                    Ok(Some(label)) => {
                        host.set_task_label(label);
                        Ok(())
                    }
                    Ok(None) => Ok(()),
                    Err(err) => throw_js_error(&ctx, err),
                }
            },
        )?;
        task.set("setLabel", set_label)?;
    }

    // setDetail(detail | null)
    {
        let host = Arc::clone(&host);
        let set_detail = Function::new(ctx.clone(), move |detail: Option<String>| {
            host.set_task_detail(detail.filter(|s| !s.trim().is_empty()));
        })?;
        task.set("setDetail", set_detail)?;
    }

    // setProgress(current, total, detail?)
    {
        let host = Arc::clone(&host);
        let set_progress = Function::new(
            ctx.clone(),
            move |current: f64, total: f64, detail: Opt<String>| {
                let cur = current.max(0.0) as u64;
                let tot = total.max(0.0) as u64;
                let formatted = match (tot > 0, detail.0.filter(|s| !s.trim().is_empty())) {
                    (true, Some(text)) => format!("{cur}/{tot} · {text}"),
                    (true, None) => format!("{cur}/{tot}"),
                    (false, Some(text)) => text,
                    (false, None) => return,
                };
                host.set_task_detail(Some(formatted));
            },
        )?;
        task.set("setProgress", set_progress)?;
    }

    // exec(argv, { cwd?, env?, timeoutMs?, streamDetail? }) -> Promise<ExecResult>
    {
        let host = Arc::clone(&host);
        let cancel = cancel.clone();
        let fallback_cwd = default_cwd.clone();
        let exec_fn = Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, argv: Vec<String>, opts: Opt<Object<'js>>| {
                    let host = Arc::clone(&host);
                    let cancel = cancel.clone();
                    let parsed = parse_exec_args(argv, opts.0.as_ref(), fallback_cwd.clone());
                    async move {
                        let (cmd, timeout, stream_detail) = match parsed {
                            Ok(spec) => spec,
                            Err(err) => return throw_js_error(&ctx, err),
                        };
                        let (detail_tx, mut detail_rx) = watch::channel::<Option<String>>(None);
                        let forwarder = if stream_detail {
                            let host_for_stream = Arc::clone(&host);
                            let cancel_stream = cancel.clone();
                            Some(host.scope().spawn_named(
                                "Forward plugin exec detail",
                                async move {
                                    loop {
                                        tokio::select! {
                                            () = cancel_stream.cancelled() => break,
                                            changed = detail_rx.changed() => {
                                                if changed.is_err() {
                                                    break;
                                                }
                                                let line = detail_rx.borrow().clone();
                                                host_for_stream.set_task_detail(line);
                                            }
                                        }
                                    }
                                },
                            ))
                        } else {
                            None
                        };

                        let outcome =
                            run_background_command(&cmd, &cancel, timeout, &detail_tx).await;
                        drop(detail_tx);
                        if let Some(handle) = forwarder {
                            handle.abort();
                        }

                        match outcome {
                            Ok(res) => {
                                let out = Object::new(ctx)?;
                                out.set("ok", res.success())?;
                                out.set("code", JsNullable(res.status.code()))?;
                                #[cfg(unix)]
                                let sig = {
                                    use std::os::unix::process::ExitStatusExt;
                                    res.status.signal().map(|s| s.to_string())
                                };
                                #[cfg(not(unix))]
                                let sig: Option<String> = None;
                                out.set("signal", JsNullable(sig))?;
                                out.set("stdout", res.stdout)?;
                                out.set("stderr", res.stderr)?;
                                Ok(out)
                            }
                            Err(err) => throw_js_error(&ctx, err.to_string()),
                        }
                    }
                },
            ),
        )?;
        task.set("exec", exec_fn)?;
    }

    // spawnDetached(argv, { cwd?, env?, externalTerminal? }) -> Promise<void>
    {
        let spawn_detached = Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, argv: Vec<String>, opts: Opt<Object<'js>>| {
                    let host = Arc::clone(&host);
                    let fallback_cwd = default_cwd.clone();
                    let parsed = (|| -> Result<_, String> {
                        if argv.first().is_none_or(String::is_empty) {
                            return Err("task.spawnDetached requires non-empty argv".to_owned());
                        }
                        let cwd = resolve_opt_cwd(opts.0.as_ref(), fallback_cwd)?;
                        let env = extract_env_pairs(opts.0.as_ref())?;
                        let external_terminal = opts
                            .0
                            .as_ref()
                            .and_then(|o| {
                                o.get::<_, Option<bool>>("externalTerminal").ok().flatten()
                            })
                            .unwrap_or(false);
                        Ok((
                            argv.into_iter().map(OsString::from).collect::<Vec<_>>(),
                            cwd,
                            env,
                            external_terminal,
                        ))
                    })();
                    async move {
                        let (argv, cwd, env, external_terminal) = match parsed {
                            Ok(spec) => spec,
                            Err(err) => return throw_js_error(&ctx, err),
                        };
                        match host.spawn_detached(argv, cwd, env, external_terminal).await {
                            Ok(()) => Ok(()),
                            Err(err) => throw_js_error(&ctx, err),
                        }
                    }
                },
            ),
        )?;
        task.set("spawnDetached", spawn_detached)?;
    }

    Ok(task)
}

fn parse_exec_args<'js>(
    argv: Vec<String>,
    opts: Option<&Object<'js>>,
    fallback_cwd: Option<PathBuf>,
) -> Result<(BackgroundCommand, Option<Duration>, bool), String> {
    let mut iter = argv.into_iter();
    let Some(program) = iter.next().filter(|s| !s.is_empty()) else {
        return Err("task.exec requires a non-empty argv array".to_owned());
    };
    let cwd = resolve_opt_cwd(opts, fallback_cwd)?;
    let env = extract_env_pairs(opts)?;
    let timeout = opts
        .and_then(|o| o.get::<_, Option<u64>>("timeoutMs").ok().flatten())
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis);
    let stream_detail = opts
        .and_then(|o| o.get::<_, Option<bool>>("streamDetail").ok().flatten())
        .unwrap_or(true);
    Ok((
        BackgroundCommand {
            program: OsString::from(program),
            args: iter.map(OsString::from).collect(),
            cwd,
            env,
        },
        timeout,
        stream_detail,
    ))
}

fn default_action_cwd(snap: &PluginContext) -> Option<PathBuf> {
    snap.current_dir
        .clone()
        .or_else(|| snap.items.first().and_then(|item| item.parent_dir.clone()))
        .or_else(|| snap.home_dir.clone())
        .filter(|p| p.is_absolute())
}

fn resolve_opt_cwd<'js>(
    opts: Option<&Object<'js>>,
    fallback: Option<PathBuf>,
) -> Result<PathBuf, String> {
    let explicit = opts
        .and_then(|o| o.get::<_, Option<String>>("cwd").ok().flatten())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let candidate = explicit.or(fallback);
    candidate
        .filter(|p| p.is_absolute())
        .ok_or_else(|| "working directory must be an absolute local path".to_owned())
}

fn extract_env_pairs<'js>(opts: Option<&Object<'js>>) -> Result<Vec<(OsString, OsString)>, String> {
    let Some(obj) = opts else {
        return Ok(Vec::new());
    };
    let Some(env_obj) = obj
        .get::<_, Option<Object<'js>>>("env")
        .map_err(|err| format!("invalid env option: {err}"))?
    else {
        return Ok(Vec::new());
    };
    let mut pairs = Vec::new();
    for prop in env_obj.props::<String, String>() {
        let (k, v) = prop.map_err(|err| format!("invalid env entry: {err}"))?;
        if !k.is_empty() && !k.contains(['=', '\0']) && !v.contains('\0') {
            pairs.push((OsString::from(k), OsString::from(v)));
        }
    }
    Ok(pairs)
}

fn build_files_object<'js>(ctx: &Ctx<'js>, host: Arc<dyn PluginHost>) -> JsResult<Object<'js>> {
    let files = Object::new(ctx.clone())?;

    {
        let host = Arc::clone(&host);
        let refresh = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>| {
                let host = Arc::clone(&host);
                async move {
                    host.refresh()
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        files.set("refresh", refresh)?;
    }

    {
        let host = Arc::clone(&host);
        let navigate = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, location: String| {
                let host = Arc::clone(&host);
                async move {
                    host.navigate(location)
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        files.set("navigate", navigate)?;
    }

    {
        let host = Arc::clone(&host);
        let open_tab = Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, location: String, opts: Opt<Object<'js>>| {
                    let host = Arc::clone(&host);
                    let activate = opts
                        .0
                        .and_then(|o| o.get::<_, Option<bool>>("activate").ok().flatten())
                        .unwrap_or(true);
                    async move {
                        host.open_tab(location, activate)
                            .await
                            .map_err(|err| Exception::throw_message(&ctx, &err))
                    }
                },
            ),
        )?;
        files.set("openTab", open_tab)?;
    }

    {
        let host = Arc::clone(&host);
        let select = Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, paths: Vec<String>, opts: Opt<Object<'js>>| {
                    let host = Arc::clone(&host);
                    let reveal_hidden = opts
                        .0
                        .and_then(|o| o.get::<_, Option<bool>>("revealHidden").ok().flatten())
                        .unwrap_or(false);
                    let path_bufs = paths.into_iter().map(PathBuf::from).collect();
                    async move {
                        host.select_paths(path_bufs, reveal_hidden)
                            .await
                            .map_err(|err| Exception::throw_message(&ctx, &err))
                    }
                },
            ),
        )?;
        files.set("select", select)?;
    }

    {
        let host = Arc::clone(&host);
        let open = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String, opts: Opt<Object<'js>>| {
                let host = Arc::clone(&host);
                let choose_app = opts
                    .0
                    .and_then(|o| o.get::<_, Option<bool>>("chooseApp").ok().flatten())
                    .unwrap_or(false);
                async move {
                    host.open_file(PathBuf::from(path), choose_app)
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        files.set("open", open)?;
    }

    {
        let host = Arc::clone(&host);
        let open_uri = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, uri: String| {
                let host = Arc::clone(&host);
                async move {
                    host.open_uri(uri)
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        files.set("openUri", open_uri)?;
    }

    {
        let host = Arc::clone(&host);
        let trash = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, paths: Vec<String>| {
                let host = Arc::clone(&host);
                let path_bufs = paths.into_iter().map(PathBuf::from).collect();
                async move {
                    host.trash_paths(path_bufs)
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        files.set("trash", trash)?;
    }

    // files.tags.{get, set, add, remove}
    let tags = Object::new(ctx.clone())?;
    {
        let host = Arc::clone(&host);
        let get_tags = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String| {
                let host = Arc::clone(&host);
                async move {
                    host.get_tags(PathBuf::from(path))
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        tags.set("get", get_tags)?;
    }
    {
        let host = Arc::clone(&host);
        let set_tags = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String, list: Vec<String>| {
                let host = Arc::clone(&host);
                async move {
                    host.set_tags(PathBuf::from(path), list)
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        tags.set("set", set_tags)?;
    }
    {
        let host = Arc::clone(&host);
        let add_tags = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String, to_add: Vec<String>| {
                let host = Arc::clone(&host);
                let path_buf = PathBuf::from(path);
                async move {
                    let mut existing = host
                        .get_tags(path_buf.clone())
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))?;
                    for tag in to_add {
                        if !existing.contains(&tag) {
                            existing.push(tag);
                        }
                    }
                    host.set_tags(path_buf, existing)
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        tags.set("add", add_tags)?;
    }
    {
        let remove_tags = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, path: String, to_remove: Vec<String>| {
                let host = Arc::clone(&host);
                let path_buf = PathBuf::from(path);
                async move {
                    let mut existing = host
                        .get_tags(path_buf.clone())
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))?;
                    existing.retain(|tag| !to_remove.contains(tag));
                    host.set_tags(path_buf, existing)
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        tags.set("remove", remove_tags)?;
    }
    files.set("tags", tags)?;

    Ok(files)
}

fn build_clipboard_object<'js>(ctx: &Ctx<'js>, host: Arc<dyn PluginHost>) -> JsResult<Object<'js>> {
    let clip = Object::new(ctx.clone())?;
    {
        let host = Arc::clone(&host);
        let read_text = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>| {
                let host = Arc::clone(&host);
                async move {
                    host.read_clipboard_text()
                        .await
                        .map(JsNullable)
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        clip.set("readText", read_text)?;
    }
    {
        let host = Arc::clone(&host);
        let write_text = Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, text: String| {
                let host = Arc::clone(&host);
                async move {
                    host.write_clipboard_text(text)
                        .await
                        .map_err(|err| Exception::throw_message(&ctx, &err))
                }
            }),
        )?;
        clip.set("writeText", write_text)?;
    }
    {
        let write_files = Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, paths: Vec<String>, mode: Opt<String>| {
                    let host = Arc::clone(&host);
                    let cut = mode.0.as_deref() == Some("cut");
                    let path_bufs = paths.into_iter().map(PathBuf::from).collect();
                    async move {
                        host.write_clipboard_files(path_bufs, cut)
                            .await
                            .map_err(|err| Exception::throw_message(&ctx, &err))
                    }
                },
            ),
        )?;
        clip.set("writeFiles", write_files)?;
    }
    Ok(clip)
}

fn build_log_object<'js>(ctx: &Ctx<'js>, plugin_id: Arc<str>) -> JsResult<Object<'js>> {
    let log = Object::new(ctx.clone())?;

    for (method, level) in [
        ("debug", tracing::Level::DEBUG),
        ("info", tracing::Level::INFO),
        ("warn", tracing::Level::WARN),
        ("error", tracing::Level::ERROR),
    ] {
        let plugin = Arc::clone(&plugin_id);
        let func = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, Rest(args): Rest<Value<'js>>| {
                let line = format_log_args(&ctx, &args);
                match level {
                    tracing::Level::DEBUG => tracing::debug!(plugin = %plugin, "{line}"),
                    tracing::Level::INFO => tracing::info!(plugin = %plugin, "{line}"),
                    tracing::Level::WARN => tracing::warn!(plugin = %plugin, "{line}"),
                    _ => tracing::error!(plugin = %plugin, "{line}"),
                }
            },
        )?;
        log.set(method, func)?;
    }
    Ok(log)
}

fn format_log_args<'js>(ctx: &Ctx<'js>, args: &[Value<'js>]) -> String {
    args.iter()
        .map(|val| {
            if let Some(s) = val.as_string()
                && let Ok(text) = s.to_string()
            {
                return text;
            }
            match ctx.json_stringify(val.clone()) {
                Ok(Some(json)) => json.to_string().unwrap_or_else(|_| format!("{val:?}")),
                Ok(None) if val.is_undefined() => "undefined".to_owned(),
                Err(JsError::Exception) => {
                    let _ = ctx.catch();
                    format!("{val:?}")
                }
                Ok(None) | Err(_) => format!("{val:?}"),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
