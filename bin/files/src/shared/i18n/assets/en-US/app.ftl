app-title = Files
focus-locations = Focus locations
focus-quick-access = Focus quick access
focus-volumes = Focus volumes
focus-tabs = Focus tabs
focus-content = Focus content table
app-menu = Menu
page-tools = Page actions
settings = Settings
settings-general = General
settings-terminal = Terminal
settings-files = File browsing
settings-extensions = Extensions
settings-performance = Performance parameters
appearance-animations-help = Applies to all Files windows. When enabled, follows the system’s reduced-motion preference.
network-loading = Reading network folders…
network-empty = No mounted network folders
place-location = Location
place-favorite-add = Bookmark selected location
place-favorite-remove = Remove bookmark
auto-focus-search = Auto-focus search
auto-focus-search-help = When enabled, typing focuses the filter field. When disabled, typing selects matching items directly.
show-hidden = Show hidden files
sidebar-show-quick-access = Show quick access in the sidebar
sidebar-show-volumes = Show volumes in the sidebar
probe-budget = Off-screen metadata probe limit
probe-budget-help = Extra off-screen items inspected per folder after loading visible items. Set to 0 to inspect visible items only.
files-advanced-content-probing = Probe headers for ambiguous and unknown files
files-advanced-content-probing-help = Read up to 8 KiB in the background for files without a unique filename match (such as .ogg or extensionless files). Turn off on slow storage or low-power hardware.
settings-performance-help = Performance tuning for directory loading, background probing, preview caching, and transfers.
settings-performance-notice-title = Confirm before editing performance parameters
settings-performance-notice = These parameters control progressive directory loading, background metadata probing, thumbnail cache limits, directory watching, and transfer buffers. Defaults are tuned for normal desktop use; improper values may increase CPU or memory usage or reduce responsiveness. Confirm to unlock editing for this session—changes apply immediately, save automatically, and can be reset to defaults at any time.
settings-performance-unlock = I understand, enable editing
files-advanced-group-streaming = Progressive directory loading
files-advanced-group-enrichment = Background metadata probing
files-advanced-group-preview = Previews and thumbnails
files-advanced-group-io = Directory watching and file transfers
files-advanced-stream-delay = Progressive listing delay
files-advanced-stream-delay-help = Time elapsed before showing partial results for a slow directory scan (25–1000 ms).
files-advanced-stream-interval = Progressive refresh interval
files-advanced-stream-interval-help = Minimum interval between partial snapshot updates during a slow directory scan (50–2000 ms).
files-advanced-stream-min-entries = Minimum items for progressive listing
files-advanced-stream-min-entries-help = Minimum entries collected before showing partial results; set to 0 to disable progressive updates.
files-advanced-enrich-concurrency = Concurrent metadata batches
files-advanced-enrich-concurrency-help = Maximum background worker batches probing metadata per folder (1–16).
files-advanced-enrich-batch-size = Items per metadata batch
files-advanced-enrich-batch-size-help = Number of entries inspected in each background probing batch (8–256).
files-advanced-child-count-limit = Subfolder item count limit
files-advanced-child-count-limit-help = Maximum direct children counted per subfolder before displaying a lower bound (100–10000).
files-advanced-enrich-priority-limit = Viewport priority queue limit
files-advanced-enrich-priority-limit-help = Maximum visible items retained in priority order while scrolling rapidly (32–1024).
files-advanced-enrich-coalesce = Metadata flush coalescing window
files-advanced-enrich-coalesce-help = Coalescing delay before updating the view with routine metadata probes (8–250 ms).
files-advanced-enrich-reorder-coalesce = Reordering flush coalescing window
files-advanced-enrich-reorder-coalesce-help = Coalescing delay when metadata probes can change sorting or filter results (30–1000 ms).
files-advanced-enrich-max-updates = Maximum buffered updates per flush
files-advanced-enrich-max-updates-help = Maximum pending metadata updates buffered before forcing an immediate UI flush (64–4096).
files-advanced-preview-workers = Preview worker concurrency
files-advanced-preview-workers-help = Concurrent background workers generating previews and thumbnails (1–8).
files-advanced-preview-cache-entries = Preview cache entry limit
files-advanced-preview-cache-entries-help = Maximum number of decoded thumbnails and metadata snapshots kept in memory (32–2048).
files-advanced-preview-cache-mib = Preview cache memory limit
files-advanced-preview-cache-mib-help = Memory budget for decoded preview thumbnails across the window (16–1024 MiB).
files-advanced-thumbnail-source-mib = Thumbnail source size limit
files-advanced-thumbnail-source-mib-help = Maximum source file size decoded for image and audio artwork thumbnails (4–256 MiB).
files-advanced-external-thumbnail-timeout = External thumbnailer timeout
files-advanced-external-thumbnail-timeout-help = Maximum time to wait for an external thumbnailer helper (video, PDF, 3D models, etc.) (2–60 s).
files-advanced-watch-debounce = Directory watch debounce
files-advanced-watch-debounce-help = Delay before reconciling filesystem change notifications into the active view (25–1000 ms).
files-advanced-watch-limit = Incremental watch path limit
files-advanced-watch-limit-help = Maximum changed paths applied incrementally before falling back to a full folder rescan (32–2048).
files-advanced-local-buffer = Local copy buffer size
files-advanced-local-buffer-help = Buffer size used when reading and writing local files during copies and cross-device moves (16–1024 KiB).
files-advanced-remote-buffer = Remote transfer buffer size
files-advanced-remote-buffer-help = Stream buffer size used when transferring files between local storage and remote servers (16–1024 KiB).
home = Home
recent = Recent
favorites = Favorites
network = Network
trash = Trash
tabs = Tabs
quick-access = Quick access
quick-access-add-current = Add current folder to Quick access
quick-access-already-added = Current folder is already in Quick access
quick-access-local-only = Only local folders can be added to Quick access
quick-access-remove = Remove from Quick access
quick-access-empty = Drag a tab here or right-click to add folders
quick-access-missing = Folder not found: { $path }
locations = Locations
scheme-location = Location
scheme-tags = Tags
scheme-sftp = SFTP
scheme-smb = SMB
new-tab = New tab
close-tab = Close current tab
next-tab = Next tab
previous-tab = Previous tab
close-this-tab = Close tab
pin-tab = Pin tab
unpin-tab = Unpin tab
favorite-add = Bookmark this location
favorite-remove = Remove bookmark
favorite-toggle = Bookmark or unbookmark
sidebar-toggle = Toggle sidebar
terminal-toggle = Toggle terminal
terminal-open-external = Open in external terminal
path-edit = Edit location
path-placeholder = Enter a path…
back = Back
forward = Forward
parent = Parent folder
refresh = Refresh
filter = Filter names
filter-placeholder = Filter this folder…
name = Name
modified = Modified
type = Type
size = Size
kind-directory = Folder
kind-file = File
kind-link = Symbolic link
kind-other = Other
kind-unknown = Unknown
accessed = Accessed
owner = Owner
group = Group
permissions = Permissions
detailed-type = Detailed type
content-text = Plain text
content-code = Code
content-document = Document
content-image = Image
content-audio = Audio
content-video = Video
content-archive = Archive
content-disk-image = Disk image
content-executable = Executable
content-shortcut = Shortcut
content-application = Application
content-font = Font
content-binary = Binary
type-link = Link to { $target }
link-broken = Broken link
link-unreachable = Unreachable link
owner-you = { $name } (You)
loading = Reading folder…
empty-directory = This folder is empty
empty-filter = No matching items
empty-collection = Nothing here yet
select-all = Select all files
deselect-all = Deselect all
selection-menu = Open selection menu
move-to-trash = Move to Trash
trash-selected = { $count ->
    [one] Move to Trash ({ $count } item)
   *[other] Move to Trash ({ $count } items)
    }
delete-permanently = Delete permanently
delete-selected = { $count ->
    [one] Delete permanently ({ $count } item)
   *[other] Delete permanently ({ $count } items)
    }
delete-confirm-title = { $count ->
    [one] Permanently delete { $count } item?
   *[other] Permanently delete { $count } items?
    }
delete-confirm-message = These items will not go to Trash. This cannot be undone.
delete-working = { $count ->
    [one] Permanently deleting { $count } item…
   *[other] Permanently deleting { $count } items…
    }
delete-done = { $count ->
    [one] Permanently deleted { $count } item
   *[other] Permanently deleted { $count } items
    }
delete-partial = { $succeeded ->
    [one] Deleted { $succeeded } item; { $failed } failed.
   *[other] Deleted { $succeeded } items; { $failed } failed.
    }
operation-cancel = Cancel
trash-working = { $count ->
    [one] Moving { $count } item to Trash…
   *[other] Moving { $count } items to Trash…
    }
trash-done = { $count ->
    [one] Moved { $count } item to Trash
   *[other] Moved { $count } items to Trash
    }
trash-partial = { $succeeded ->
    [one] Moved { $succeeded } item; { $failed } failed.
   *[other] Moved { $succeeded } items; { $failed } failed.
    }
selection-changed = The selection or location changed. Open the menu again.
copy-files = Copy
cut-files = Cut
paste-files = Paste
copy-selected-files = { $count ->
    [one] Copy selected ({ $count } item)
   *[other] Copy selected items ({ $count } items)
    }
cut-selected-files = { $count ->
    [one] Cut selected ({ $count } item)
   *[other] Cut selected items ({ $count } items)
    }
copy-prepared = { $count ->
    [one] Copied { $count } item
   *[other] Copied { $count } items
    }
cut-prepared = { $count ->
    [one] Cut { $count } item. Original is moved only after a successful paste.
   *[other] Cut { $count } items. Originals are moved only after a successful paste.
    }
paste-working = Pasting files…
copy-done = { $count ->
    [one] Copied { $count } item
   *[other] Copied { $count } items
    }
move-done = { $count ->
    [one] Moved { $count } item
   *[other] Moved { $count } items
    }
transfer-partial = { $succeeded ->
    [one] Completed { $succeeded } item; { $failed } failed.
   *[other] Completed { $succeeded } items; { $failed } failed.
    }
clipboard-no-files = The clipboard contains no files to paste.
clipboard-update-failed = File operations finished, but the clipboard could not be updated: { $error }
clipboard-cancel-failed = Could not cancel cut: { $error }
portal-file-transfer-failed = Could not retrieve sandboxed files: { $error }
location-changed = The current location changed. Open the menu again.
open-directories-only = Only folders can be opened in new tabs.
copy-selected-paths = { $count ->
    [one] Copy selected path ({ $count } item)
   *[other] Copy selected paths ({ $count } items)
    }
paths-copied = { $count ->
    [one] Copied { $count } path
   *[other] Copied { $count } paths
    }
open-directories-new-tabs = { $count ->
    [one] Open in { $count } new tab
   *[other] Open in { $count } new tabs
    }
open = Open
open-with = Open with…
open-in-new-tab = Open in new tab
copy-path = Copy path
path-not-text = This path contains non-UTF-8 bytes and cannot be copied as lossless text.
local = Local
item-count = { $count ->
    [one] { $count } item
   *[other] { $count } items
    }
directory-item-count = { $count ->
    [one] { $count } item
   *[other] { $count } items
    }
directory-item-count-at-least = { $count ->
    [one] ≥ { $count } item
   *[other] ≥ { $count } items
    }
filter-count = { $total ->
    [one] Showing { $visible } of { $total } item
   *[other] Showing { $visible } of { $total } items
    }
selection-count = { $count } selected
warning-count = { $count ->
    [one] { $count } item has incomplete information
   *[other] { $count } items have incomplete information
    }
load-failed = Cannot open this location
load-cancelled = Loading cancelled.
retry = Retry
clear-recent = Clear recent files
clear-recent-confirm-title = Clear recent files?
clear-recent-confirm-message = This clears the shared desktop recent-files history used across applications. The files themselves are not deleted.
clear-recent-confirm-ok = Clear
clear-recent-done = Recent files history cleared.
recent-remove = Remove from recent
about = About
rename = Rename
rename-title = Rename “{ $name }”
rename-message = Enter a new name. Existing items are never overwritten.
rename-placeholder = New name…
rename-confirm = Rename
rename-working = Renaming…
rename-done = Renamed to { $name }
rename-failed = Could not rename the item: { $error }
rename-error-empty = Enter a name.
rename-error-separator = The name cannot contain a path separator.
rename-error-reserved = “.” and “..” cannot be used as names.
rename-error-unchanged = The name is unchanged.
rename-error-invalid = The name contains an invalid character.
rename-target-exists = An item named “{ $name }” already exists.
details-toggle = Toggle details panel
preview-empty = Select an item to see details
preview-multiple = { $count ->
    [one] { $count } item selected
   *[other] { $count } items selected
    }
transfer-working = { $count ->
    [one] Transferring { $count } item…
   *[other] Transferring { $count } items…
    }
rename-not-text = This name contains non-UTF-8 bytes and cannot be edited as text.
columns-configure = Configure columns
columns-title = Columns
columns-scope = Apply to
columns-scope-folder = Current folder
columns-scope-global = Default for this application
columns-visible-group = Visible ({ $count })
columns-hidden-group = Hidden ({ $count })
columns-drag = Drag to reorder
columns-drop-end = Drop here to move to the end
columns-move-up = Move up
columns-move-down = Move down
columns-apply = Apply
columns-restore = Use this application's default columns
columns-state-unavailable = Saved state could not be read, so column settings were not saved.
picker-file-type = File type
picker-next-filter = Switch to the next file type
picker-all-files = All files
picker-read-only = Open read-only
picker-cancel = Cancel
picker-confirm = Select
picker-confirm-directory = Select folder
picker-select-directory = Select a folder.
picker-not-directory = Only folders can be selected.
picker-select-file = Select one file.
picker-missing = The selected file no longer exists.
picker-not-file = Only a regular file can be selected; open a folder first.
picker-filter-mismatch = The selected file does not match the current type filter.
picker-empty-files = No files match this type filter.

view-list = List view
view-grid = Grid view
sort = Sort files
sort-descending = Descending order

view-toggle = Switch grid/list view

picker-save = Save
picker-file-name = File name
picker-overwrite-title = Replace existing file?
picker-overwrite-message = This location already contains this file. The application will be allowed to replace it.

help = Help
page-return = Back

help-application = Application
help-tabs = Tabs
help-navigation = Navigation
help-view = File view
help-files = File operations
help-selection = Selection
help-locations = Volumes and locations
help-trash = Trash
help-terminal = Terminal
help-focus = Focus navigation
help-notifications = Notifications
help-dialogs = Dialogs

help-select-tab = Select file tab 1–9

unpin-close-title = Unpin and close tab?
unpin-close-message = “{ $name }” is pinned.
unpin-close-confirm = Unpin and close

loading-volume = Volume { $name }

new-window = New window

tags-title = Tags
tags-enabled = Enable tags
tags-backend = Tags backend
tags-backend-baloo = Baloo
tags-control-command = Baloo control executable
tags-kio-command = KIO client executable
tags-command-hint = Leave unset to discover from PATH. Custom values must point to an executable file.
tags-checking = Checking Baloo commands and the tags plugin…
tags-ready = Baloo is available
tags-unavailable = Tags backend unavailable
tags-detect = Check backend again
tags-disabled = Tags are disabled. Enable them in Settings → Extensions.
tags-show-parent = Show in containing folder
tags-edit = Edit tags…
tags-loading = Reading tags…
tags-saving = Saving tags…
tags-saved = Tags saved.
tags-none = No tags

tags-add = Add tag
tags-remove = Remove tag

tags-editor-title = Edit tags
tags-add-placeholder = Add a tag…
tags-delete = Delete tag
tags-delete-title = Delete tag?

recursive-search = Search subfolders
search-placeholder = Search folder and subfolders…
search-local-only = Recursive search is only available in local folders.
search-scope-group = Search scope
search-scope-current = This folder only
search-scope-subfolders = Include subfolders
search-scanning-compact = Scanning… { $scanned }
search-stop = Stop
search-expand-all = Expand all
search-collapse-all = Collapse all
search-expand-dir = Expand folder
search-collapse-dir = Collapse folder
search-exit = Exit search
search-idle-prompt = Type to search this folder and subfolders
search-loading = Searching subfolders…
search-in-subfolders-action = Search in subfolders
search-empty = No matching items in subfolders
search-summary = { $matched ->
    [one] { $matched } match in subfolders (scanned { $scanned })
   *[other] { $matched } matches in subfolders (scanned { $scanned })
    }
search-truncated = Showing first { $matched } matches (limit reached) — refine your query
search-failed = Search failed: { $error }
search-footer-count = { $matched ->
    [one] { $matched } match
   *[other] { $matched } matches
    }
search-footer-scanning = { $matched ->
    [one] Searching… { $matched } match
   *[other] Searching… { $matched } matches
    }
tags-delete-message = Remove this tag and its subtags from associated files. The files will be kept. This cannot be undone.
tags-deleted = Tag deleted.
tags-delete-cancelled = Tag deletion cancelled after removing { $deleted } { $deleted ->
    [one] tag
   *[other] tags
}.
template-create-cancelled = File creation cancelled.
template-create-warning = Created “{ $name }” with warnings: { $warnings }

thumbnailers-title = External thumbnailers
thumbnailers-enabled = Enable external thumbnailers
thumbnailers-enabled-help = Use installed system thumbnailers to generate previews for videos, PDFs, documents, ebooks, fonts, and more.
thumbnailers-use-bwrap = Isolate helpers with Bubblewrap (bwrap)
thumbnailers-use-bwrap-help = Recommended. Runs external thumbnailers inside an isolated sandbox; turn off to execute helpers directly if bubblewrap is not installed and you trust your thumbnailers.
thumbnailers-use-bwrap-unsupported-help = Bubblewrap (bwrap) sandboxing is only available on Linux; external thumbnailers run unsandboxed on this platform.
thumbnailers-unsandboxed-warning = Bubblewrap sandboxing is off: external thumbnailers run directly with access to your session environment. Installing bubblewrap and enabling isolation is recommended.
thumbnailers-unsandboxed-warning-non-linux = Bubblewrap (bwrap) sandboxing is not supported on this platform. External thumbnailers run directly without mount isolation (shell parsing remains disabled, with timeout and output limits).
thumbnailers-bwrap-command = Bubblewrap (bwrap) executable
thumbnailers-bwrap-hint = Leave unset to discover bwrap from PATH. Custom values must point to an executable file when sandbox isolation is enabled.
thumbnailers-checking = Checking sandbox and thumbnailers…
thumbnailers-ready = bwrap sandbox is available ({ $count } thumbnailers found)
thumbnailers-ready-empty = bwrap sandbox is available, but no .thumbnailer entries were found (install helpers such as ffmpegthumbnailer)
thumbnailers-unsandboxed-ready = Found { $count } external thumbnailers
thumbnailers-unsandboxed-empty = No .thumbnailer entries were found in XDG data directories (install helpers such as ffmpegthumbnailer)
thumbnailers-unavailable = bwrap sandbox unavailable
thumbnailers-unsupported-platform = Bubblewrap (bwrap) sandboxing is only supported on Linux. Turn off sandboxing above to run external thumbnailers directly.
thumbnailers-not-found = bwrap executable not found: { $path } (install bubblewrap, or turn off sandboxing above to run directly)
thumbnailers-not-executable = Configured path is not executable: { $path }
thumbnailers-probe-failed = bwrap sandbox check failed: { $detail }
thumbnailers-detect = Re-check thumbnailers
thumbnailers-discovered = Discovered thumbnailers
thumbnailers-user-badge = User
thumbnailers-cat-video = Video
thumbnailers-cat-audio = Audio
thumbnailers-cat-pdf = PDF
thumbnailers-cat-office = Office
thumbnailers-cat-ebook = Ebooks
thumbnailers-cat-comics = Comics
thumbnailers-cat-document = Documents
thumbnailers-cat-font = Fonts
thumbnailers-cat-image = Images
thumbnailers-cat-3d = 3D models
thumbnailers-cat-other = Other
thumbnailers-list-sep = ,{" "}
thumbnailers-formats-count = { $summary } · { $count } formats
thumbnailers-tooltip-more = { $shown } (+{ $rest } more)

desktop-entry-untrusted-title = Launch untrusted desktop file?
desktop-entry-untrusted-message = “{ $file }” is not marked as executable. Continuing will mark it as executable and run the target below. If you do not trust this file, click Cancel.
desktop-entry-untrusted-continue = Continue
desktop-entry-confirm-name = Name: { $name }
desktop-entry-confirm-command = Command: { $command }
desktop-entry-confirm-url = Target URL: { $url }
desktop-entry-confirm-workdir = Working folder: { $dir }
desktop-entry-allow-launching = Allow launching
desktop-entry-disallow-launching = Disallow launching
details-file-name = File name
details-description = Description
details-command = Command
details-target-url = Target URL
details-working-dir = Working folder
details-desktop-trust = Launcher trust
details-desktop-trusted = Trusted
details-desktop-untrusted = Untrusted (asks before launching)
details-referrer = Referrer
details-email-from = Email sender
details-email-subject = Email subject
details-email-message-id = Email message ID
details-charset = Character encoding

archive-compressed-size = Compressed size
archive-browse = Browse archive
archive-browse-new-tab = Browse archive in new tab
archive-loading = Reading archive…
archive-extracting-preview = Extracting preview…
archive-preview-too-large = This file exceeds the preview size limit ({ $limit }).
archive-picker-local = Archives cannot be opened in the file picker.
archive-password-title = Unlock archive
archive-password-message = “{ $name }” is encrypted. Enter its password to browse or preview its contents.
archive-password-placeholder = Password…
archive-password-required = Enter a password.
archive-password-wrong = Incorrect password. Please try again.
archive-password-unlock = Unlock
archive-extract-here = Extract Here
archive-extract-to = Extract To…
archive-extract-all = Extract All…
archive-extract-selected = Extract Selected…
archive-extracting = Extracting archive…
archive-extract-done = { $count ->
    [one] Extracted { $count } item
   *[other] Extracted { $count } items
    }
archive-extract-done-skipped = Extracted { $succeeded } items, skipped { $skipped }.
archive-extract-cancelled = Extraction cancelled.
archive-extract-failed = Could not extract archive: { $error }
archive-extract-notify-title = Extraction complete
archive-extract-notify-failed-title = Extraction failed
archive-task-running = An archive operation is already running in this tab.
archive-paste-local-only = Archive items can only be pasted into a local folder.
archive-compress = Compress…
archive-compress-title = Compress to archive
archive-compress-single-summary = Compress “{ $name }”
archive-compress-sources-count = { $count ->
    [one] Compress { $count } item
   *[other] Compress { $count } items
    }
archive-compress-name-label = Archive name
archive-compress-name-placeholder = archive.zip
archive-compress-format-label = Format
archive-compress-level-label = Compression level
archive-compress-level-fast = Fast
archive-compress-level-normal = Normal
archive-compress-level-maximum = Maximum
archive-compress-password-label = Password (optional)
archive-compress-password-placeholder = Leave empty for no password
archive-compress-password-hint = Encrypts archive contents with AES-256.
archive-compress-confirm-password-label = Confirm password
archive-compress-confirm-password-placeholder = Re-enter password
archive-compress-encrypt-filenames = Encrypt file names
archive-compress-error-empty-name = Enter an archive name.
archive-compress-error-invalid-name = The archive name cannot contain path separators or control characters.
archive-compress-error-password-mismatch = Passwords do not match.
archive-compress-submit = Compress
archive-compress-working = Creating archive…
archive-compress-done = Created archive “{ $name }”
archive-compress-cancelled = Archive creation cancelled.
archive-compress-failed = Could not create archive: { $error }
archive-compress-notify-title = Archive created
archive-compress-notify-failed-title = Archive creation failed
