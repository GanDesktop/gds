# Task Ownership & Application Shutdown

`gds::service::task_manager` coordinates cancellation and completion barriers across Tokio tasks, blocking pool jobs, dedicated OS threads, child processes, and UI-thread futures. The core service has no dependency on `zgui`, `ui`, or logging.

```text
FilesProcess
├── ProcessResources
│   ├── Supervisor
│   │   ├── Tokio Runtime
│   │   └── Root Scope (cancellation, completion tracking, optional diagnostics)
│   ├── Optional shared in-memory log Store
│   ├── Desktop appearance snapshot
│   ├── System fonts (Fontconfig and SVG database)
│   ├── External thumbnail quota
│   └── Keyring endpoint lock table
├── MIME catalog
│   └── Current generation (database, ancestors, descriptions)
└── PreviewSession (retained remote preview directories)
```

Files owns this tree until its UI loop returns. Images uses the shared `ProcessResources` portion. Files emits the tree as a single debug log entry at startup. Use `RUST_LOG=gds_files::app=debug gds-files` for stderr, or `gds-files --enable-logs` to view it in the Logs window with the default filter. [Files process owner](../../bin/files/src/app.rs) · [Shared process resources](../../src/app/process.rs)

## Resource ownership and cleanup

| Owner | What belongs there | When and how to release it |
| --- | --- | --- |
| Window | Its UI state, subscriptions, timers and work that only serves that window | Attach them to the window's stable reactive `Owner`. Closing the window removes its registrations and cancels its child task scope. [Window task scopes](../../src/app/task_manager.rs#L44) |
| Application root | Services used across windows and accepted work that must finish after the initiating window closes | Install reactive services under `Gds::with` and track accepted writes on the application scope. Root teardown requests cancellation, and `Supervisor::shutdown` waits for tracked cleanup. [Root teardown](../../src/app.rs#L162) |
| Process | Resources shared for the entire run, such as Files' session preview directories | The OS reclaims process memory on exit. Rust statics do not run destructors at exit. Put required external cleanup on the normal shutdown path, after the last user of the resource has finished. Files drains the supervisor before removing its session preview directories. [Files shutdown](../../bin/files/src/app.rs) |

A shared registry and its entries can have different owners. The application can own the registry while each window owns its registration. Register the cleanup when inserting the entry and match the window's ID or registration token before removing it. This lets a window close and reopen under the same lookup key without its earlier cleanup removing the new entry. The log window uses this pattern. [Window cleanup](../../src/ui/views/logs/window.rs#L133) · [Identity check](../../src/app/ui.rs#L363)

## Scope Hierarchy & Admission

- **Single root per process**: Desktop apps construct one `Supervisor::new(enable_logs)` before entering `zgui` and expose its root `Scope` via `Gds::current().tasks().scope()`. Services receive derived `Scope`s—never raw Tokio `Handle`s.
- **Owners vs workers**: `scope.child()` (or `named_child`) returns an `Owner`. Store the `Owner` in the view or service managing that lifetime, and pass cloned `Scope`s or cancellation tokens into spawned workers. Retaining an `Owner` inside its own worker prevents drop-driven cancellation.
- **Serialized admission**: `track`, `spawn`, `spawn_cancellable`, `spawn_blocking`, and `spawn_thread` register completion with the scope and every ancestor *before* scheduling execution. Once `shutdown()` begins on a scope, new registrations on that scope or any descendant are rejected immediately.

## Cancellation vs Completion

Requesting cancellation (via token or dropping an `Owner`) is distinct from completion (releasing resources). `scope.shutdown().await` seals admission, triggers cancellation across the subtree, and awaits all registered work. Never call `shutdown().await` from inside a task registered in that same subtree.

| Workload | Required Policy |
| --- | --- |
| Disposable UI updates & debounce timers | Keep `zgui::reactive::Task` on its reactive `Owner`; disposing the owner cancels it immediately. |
| Long-lived services | Observe `cancel.cancelled()` inside the service loop, stop accepting requests, flush/close resources, then return. |
| Accepted writes & file mutations | Register on the application scope before starting so accepted writes finish cleanly even if the originating view closes. |
| Dedicated OS threads (`spawn_thread`) | Observe a token or wakeable channel and release device/file handles before returning. |
| Child processes (`process::output`, `ChildGuard`) | Terminate process groups according to service policy and reap before releasing the completion guard. |
| User-launched external apps | Hand off ownership to the desktop session; never kill them when GDS exits. |

> [!IMPORTANT]
> Never wrap a resource supervisor in an outer `tokio::select!` that drops the supervisor future upon cancellation—doing so discards the cleanup code that flushes buffers or reaps child processes. Handle `cancel.cancelled()` *inside* the supervisor loop and run cleanup afterward.

```rust,ignore
let owner = app_scope.named_child("Preferences writer");
let cancel = owner.token();
let _task = owner.spawn_named("Drain preference snapshots", async move {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            cmd = commands.recv() => {
                let Some(cmd) = cmd else { break };
                handle(cmd).await;
            }
        }
    }
    writer.flush().await;
});
```

### Adapter Semantics

- `spawn` / `spawn_named`: Returns `Task<T>` reporting closed admission, missing executor, or panic. Dropping `Task<T>` detaches the handle while keeping completion tracked by the scope.
- `spawn_cancellable`: Aborts the future immediately when its scope cancels (use only when dropping the future mid-await is resource-safe). `cancel_on_drop` also aborts if the caller drops `Task<T>`.
- `Group`: Dynamic set of child tasks gated by the same scope admission.
- `scope.track(future)`: Wraps a resource-owning future scheduled onto the UI thread (`zgui::reactive::spawn_local`) or another async executor.

## `zgui` Lifecycle Integration (`Gds` & `Tasks`)

Files and Images attach their reactive root with `ProcessResources::install_gds()`. The UI gets a root scope, the optional log store and handles to the enabled services. An embedded host using `Gds::install` can keep its own background executor across short-lived UI roots. [UI attachment](../../src/app/process.rs#L50)

Closing windows cancels their child reactive `Owner`s and derived `Tasks::owner_scope` handles. When the `zgui` event loop exits, `Gds` teardown cancels the root scope and `Supervisor::shutdown` seals admission and drains all tracked service cleanup before dropping the Tokio runtime.

## Task Inspection (`--enable-logs`)

When started with `--enable-logs`, opening the Debug window (`Ctrl+Shift+L` / `Cmd+Shift+L`) exposes a read-only **Tasks** tab backed by `scope.inspector()` (weak reference; never retains scopes or cancels work).

- Shows live scope hierarchy, responsibility labels (`spawn_named`), execution kind, elapsed duration, source location, and `Active` vs `Cancelling` status.
- Select a scope to see its parent, direct child and task counts, and creation site. The disclosure arrow folds the branch. A service scope can stay open between requests. One-shot UI work disappears at completion and shares a cancellation token with other work owned by the same reactive owner.
- Without `--enable-logs`, `Supervisor::new(false)` allocates zero diagnostic records, labels, or timers.
