recycle-loading = Reading Trash…
recycle-empty = Trash is empty
recycle-load-failed = Cannot read Trash
recycle-unsupported = Trash is not available on this system.
recycle-original-location = Original location
recycle-deleted-at = Deleted
recycle-restore = Restore
recycle-restore-selected = { $count ->
    [one] Restore selected ({ $count } item)
   *[other] Restore selected ({ $count } items)
    }
recycle-restore-working = { $count ->
    [one] Restoring { $count } item…
   *[other] Restoring { $count } items…
    }
recycle-restore-done = { $count ->
    [one] Restored { $count } item
   *[other] Restored { $count } items
    }
recycle-restore-partial = { $succeeded ->
    [one] Restored { $succeeded } item; { $failed } did not complete or encountered errors. See details.
   *[other] Restored { $succeeded } items; { $failed } did not complete or encountered errors. See details.
    }
recycle-restore-records-left = Restored { $count ->
    [one] { $count } item
   *[other] { $count } items
    }, but { $records_left ->
    [one] { $records_left } Trash record
   *[other] { $records_left } Trash records
    } could not be cleaned up.
recycle-purge-selected = { $count ->
    [one] Delete permanently ({ $count } item)
   *[other] Delete permanently ({ $count } items)
    }
recycle-purge-working = { $count ->
    [one] Permanently deleting { $count } item…
   *[other] Permanently deleting { $count } items…
    }
recycle-purge-done = { $count ->
    [one] Permanently deleted { $count } item
   *[other] Permanently deleted { $count } items
    }
recycle-purge-partial = { $succeeded ->
    [one] Deleted { $succeeded } item; { $failed } did not complete or encountered errors. See details.
   *[other] Deleted { $succeeded } items; { $failed } did not complete or encountered errors. See details.
    }
recycle-purge-records-left = Deleted { $count ->
    [one] { $count } item
   *[other] { $count } items
    }, but { $records_left ->
    [one] { $records_left } Trash record
   *[other] { $records_left } Trash records
    } could not be cleaned up.
recycle-purge-confirm-title = { $count ->
    [one] Delete { $count } item from Trash permanently?
   *[other] Delete { $count } items from Trash permanently?
    }
recycle-purge-confirm-message = These items will be removed permanently. This cannot be undone.
recycle-purge-confirm-ok = Delete permanently
recycle-empty-action = Empty Trash
recycle-empty-confirm-title = Empty Trash?
recycle-empty-confirm-message = { $count ->
    [one] { $count } listed item will be deleted permanently. This cannot be undone.
   *[other] All { $count } listed items will be deleted permanently. This cannot be undone.
    }
recycle-empty-confirm-ok = Empty Trash
