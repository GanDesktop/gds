# Resource ownership and lifetimes in the GDS library and GDS Files

[简体中文](i18n/zh-CN/files-and-shared-resource-lifetimes.md)

Each GUI process has one bootstrap-owned structure responsible for creating, sharing and releasing its process-wide resources. The application root owns services shared by its windows, and each window releases its own resources on close. [Ownership rules](task-manager.md#resource-ownership-and-cleanup) · [Static-state review](../reviews/statics-and-constants.md)

## Process resources owned by bootstrap

Files bootstrap owns `FilesProcess`, which contains the shared `ProcessResources` and the Files-specific preview session and MIME catalog. The shared portion holds the supervisor, optional log store, desktop appearance, system fonts and feature-gated thumbnail quota and keyring endpoint locks. Browser and picker windows share the preview session. Browser and properties windows share the thumbnail quota. Images owns a separate instance of the same structure in its process. [Files owner](../../bin/files/src/app.rs) · [Shared resources](../../src/app/process.rs)

On normal exit Files drains registered work, cleans this session's preview directories and releases the runtime. Use `RUST_LOG=gds_files::app=debug gds-files` to see the resource tree on stderr, or `gds-files --enable-logs` to see it in the Logs window with the default filter. [Shutdown order](../../bin/files/src/app.rs) · [Resource tree](task-manager.md)

| Process owner | Resource and refresh |
| --- | --- |
| `ProcessResources.desktop_appearance` | Holds the last successful desktop portal settings. In each process, startup, the application listener and background theme and icon resolution share that process’s snapshot. Standalone callers retain the `DesktopAppearance` returned by `prime_session().await` and pass its `snapshot()` to `prepare_for_desktop`. [Desktop appearance](../../src/appearance/desktop.rs) |
| `ProcessResources.fonts` | Owns system fonts. Fontconfig defaults and the installed-family list validate their input files and environment. SVG thumbnails and the image engine share a font database and fallback rules. Rendering workers check its sources at most once every five seconds while in use. In-flight jobs can finish on an older font database. [Font service](../../src/service/fonts.rs) · [SVG fonts](../../src/service/fonts/svg.rs) |
| `FilesProcess.mime` | Owns the current MIME database and its ancestor and description caches. Each cache holds up to 2,048 entries, including misses for descriptions. Files loads the first database on a worker before opening a window or handling an open request. The executable open check uses the same rules. F5 requests a new generation for the process. Repeated requests are coalesced, with one database read in flight. Windows refresh on publication, including previously missing XML descriptions. In-flight work retains its original generation. [Files MIME catalog](../../bin/files/src/entities/file/api/directory/content/service.rs) · [Shared MIME-Info reader](../../src/service/desktop/mime.rs) |

## Application and window cleanup

The tables below record the implemented owners and teardown behavior. To verify a change, run the repository's `just lint`, `just fmt-check` and `just test` for the affected targets. Use the headless window driver for UI behavior and the Files desktop test entry point for native activation. [Repository checks](../../justfile#L103) · [Files test entry points](../apps/files/testing.md)

### Files properties windows

**Implemented.** The Files application host owns the path index used by both desktop commands and browser windows. It holds weak references so requests for the same path can reuse a pending or open window. The window owner releases its registration and cancels its properties scope on close. Cleanup checks the registration identity before removing an entry. [Desktop command dispatch](../../bin/files/src/app/windows.rs#L267) · [Properties windows](../../bin/files/src/pages/workspace/panes/inspection/details.rs#L1200)

**Acceptance.** Opening A twice yields one properties window and the second request can still activate it with a startup token. Open B and close A. Only B remains registered and usable. Reopen A and trigger delayed cleanup from its predecessor. The new A stays registered. Closing a window cancels its dedicated scope. An uninterruptible read already in progress may finish, and its result must be discarded after close.

### Application-owned services

| Owner | Resources and teardown |
| --- | --- |
| GDS reactive root | Holds the service registry in owner-managed storage. The UI thread remembers a lookup handle. Retaining an old reactive owner cannot keep the services registered or resolve a replacement application. [Application root](../../src/app.rs) |
| GDS UI | Holds pending application reports as plain data. A focused window receives each pending report once. Each window owns its queue and timers. An asynchronous window action captures its destination before it starts. Closing its window discards late reports. [Notification routing](../../src/ui/feedback/notifications/routing.rs) |
| Files application root | Shares clipboard offers and preferences among browser and picker windows. Shutdown clears the registration and clipboard contents and drains accepted preference writes. An old window keeps its own service handles during cleanup. [Clipboard](../../bin/files/src/shared/lib/clipboard.rs) · [Preferences](../../bin/files/src/entities/preferences/service.rs) |
| GDS UI desktop artwork | Windows share image handles keyed by the selected embedded artwork. Root teardown releases the cache’s zgui image registrations. Standalone callers own the images they request. [Desktop artwork](../../src/ui/primitives/metadata.rs) |
| Application appearance service | Starts one desktop portal listener. Connection failures back off to a maximum of 30 seconds and cancellation interrupts both connection and delay. New settings propagate after the portal recovers. [Listener](../../src/appearance/portal.rs) |
| Files volume service | Coordinates ongoing keyring lookups by volume across its windows. The lookup guard releases the entry on cancellation or completion. [Volume service](../../bin/files/src/entities/location/api/volumes/service.rs) |
| Files drag registry | A drop target can look up another window’s active drag in the same application. Each workspace owns its entry and clears it when the drag ends or its window closes. [Drag sources](../../bin/files/src/pages/workspace/state/drag_sources.rs) |
| Files Places service | Quick Access, built-in folder icons and themed icon candidates read the same XDG user directory snapshot. The existing watcher reloads it when a special directory is reassigned. [Places](../../bin/files/src/entities/location/places.rs) · [Folder icons](../../bin/files/src/entities/file/ui/icon.rs) |
| Fluent catalog | Owns the set of missing keys for which it has emitted a warning. Replacing the catalog releases that set when the last reader finishes. [Catalog](../../src/i18n.rs) |

### Window-owned services

| Owner | Resources and teardown |
| --- | --- |
| Window time controls | A regular GDS application uses one Tokio clock. A standalone window or one without a Tokio runtime shares one tick signal and one timer among its components. The final subscriber stops the timer. A standalone application's format follows its reactive root. [Clock](../../src/ui/controls/time.rs) |
| Menus and popovers | Each window hosts its transient dismissal callbacks. Opening a modal dismisses overlays in that window. Dropping a guard unregisters its callback. [Transient registry](../../src/app/ui.rs) |
| Window keyboard hints and focus | The window owns its keytip scopes and occlusion surfaces, focus contours and input modality listeners. Closing it releases the registrations while other windows continue handling input. To observe focus from another scope, create the `use_focus_visible` signal in the original window. [Keytips](../../src/ui/interaction/keytips.rs) · [Focus](../../src/ui/interaction/region.rs) |
| Files workspace | Each workspace owns its editor dialogs, drag coordinator and device-removal observer. Closing it disposes of them and unregisters the workspace’s drag source. [Editor dialogs](../../bin/files/src/pages/workspace/panes/inspection/dialogs.rs) · [Drag coordinator](../../bin/files/src/pages/workspace/panes/drag/coordinator.rs) · [Device observer](../../bin/files/src/pages/workspace/operations/devices.rs) |

### Lifecycle regression checks

- **One window closes while another stays open.** Headless windows exercise notification focus changes, late operation failures, removal of a standalone clock's last subscriber and modal keytip scope isolation. [Notifications](../../src/ui/feedback/notifications/tests.rs) · [Clocks](../../src/ui/controls/time/tests.rs) · [Keytips](../../src/ui/interaction/keytips/tests.rs)
- **Old callbacks cannot alter a new session.** The tests close and reopen drag sources before delivering late callbacks, reinstall the application root before invoking old clipboard handles, and check the zgui registration after releasing the last reference to a desktop image. [Drag sources](../../bin/files/src/pages/workspace/panes/drag/tests.rs) · [Clipboard](../../bin/files/src/shared/lib/clipboard/tests.rs) · [Desktop artwork](../../src/ui/views/about/tests.rs)
- **System configuration changes during a session.** Tests rewrite a temporary XDG user directory configuration and exercise repeated outages, recovery and shutdown cancellation against a test D-Bus service. [XDG configuration](../../bin/files/src/entities/location/places/tests.rs) · [Desktop appearance](../../src/appearance/portal/tests.rs)
- **A worker keeps its inputs during reload.** The document-open test captures an executable MIME rule generation before replacing its source files. The SVG tests retain one font snapshot while another is published and compare a text-only SVG pixel for pixel through the thumbnail and image-engine renderers. [Two-window refresh](../../bin/files/src/pages/workspace/navigation/tests.rs) · [Document opening](../../src/service/desktop/client/tests.rs) · [SVG font snapshots](../../src/service/fonts/svg/tests.rs) · [Thumbnail rendering](../../src/service/file_inspection/thumbnail/tests.rs)

### Request-scoped system inputs

Recent files, D-Bus requests, clipboard transfers and Files location parsing obtain one local hostname per URI batch. Later requests see a machine rename. The public `local_hostname()` returns `Option<String>`. Call `.as_deref()` to pass the result to APIs taking `Option<&str>`. [Recent files](../../src/service/desktop/recent_files.rs) · [Clipboard](../../bin/files/src/shared/lib/clipboard/protocol.rs)

### Static data and platform contracts

Embedded hosts can configure a log window before installing GDS. The pre-install options slot and the process-wide zgui executor adapter still support these lifecycle boundaries. Embedded definitions, protocol constants, ID counters and native-library synchronization locks remain valid as static data. [Log bootstrap](../../src/app/ui.rs) · [Executor adapter](../../src/app/process.rs)

The recent-file writer and EXIF preservation findings concern data integrity and are tracked separately in the [static-state review](../reviews/statics-and-constants.md).
