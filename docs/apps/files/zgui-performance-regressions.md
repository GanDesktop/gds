# GDS Files performance regressions after the zgui migration

This review compares the last GPUI revision (`5fc77a8`), the zgui merge (`e1b970f`), and the audited Files revision (`e35b6da`). The six findings cover directory browsing and window startup. Two also affect correctness. Refreshing a directory can clear a selection, and a watched directory can show a new folder without its child count. [Migration diff](https://github.com/GanDesktop/gds/compare/5fc77a86f9707ae7ecabde75767cb114f19d10b0...e1b970f9f0460c1372d1f2b197b1c2502a810ba0)

The measurements below come from four headless Files fixtures. They counted calls to the sorter and `Row::key`, recorded the entries queued for metadata probes, and inspected view and navigation state. Timing on a hardware renderer, cold-start latency, and retained heap bytes were outside the measurement scope.

## 1. Directory scans hide partial results and clear selections on refresh

GPUI displayed the first nonempty snapshot while a scan continued. When several cumulative snapshots were waiting, it took the newest one. It deferred pruning the selection until the scan finished, so an entry absent from an early batch could still be selected when it arrived. The GPUI refresh test exercised this with partial batches of 10 and 25 out of 40 entries. [GPUI table][old-table] · [Snapshot coalescing][old-partial] · [Refresh test][old-refresh-test]

The zgui loader rebuilds the rows for each accepted snapshot, but the file pane shows the loading indicator until the final result. Each rebuild also drops selection, cursor, and anchor keys absent from that snapshot. In a controlled refresh of 40 files, the 40th file was selected before the first 10 entries were delivered. The model then held 10 rows, the pane still showed the loading indicator, and the selection was empty. When all 40 rows appeared, the selection was still empty. [Partial snapshot handling][partials] · [File pane][file-body] · [Selection pruning][pruning]

## 2. Filtering and folder counts repeat the full sort

GPUI reused the directory's existing order for the default sort. For other sort orders it cached the sorted entries by snapshot and sort settings, so filter edits could reuse them. When metadata preserved row order and filter membership, GPUI could update rows in place and skip repainting if the viewport and preview were unaffected. [GPUI sort cache][old-sort] · [GPUI metadata updates][old-update]

In zgui, rebuilding a directory view filters the indices, sorts every match, constructs the rows, and rebuilds the selection index. A changed display field such as a folder's child count triggers that path even when the folder is offscreen and the view is sorted by name. [Directory row construction][project] · [Selection index][backing] · [Enrichment updates][reproject]

Two inputs exposed the extra work. With 40 files named `entry-00.txt` through `entry-39.txt`, sorted by descending name, filtering to `entry`, then `entry-2`, then clearing the filter passed **40, 10, and 40** indices to the sorter. Opening 700 real subdirectories under the default name sort and letting their child counts populate produced **three sorter calls on all 700 rows** in that run.

## 3. Scrolling spends the offscreen probe budget again and can delay visible rows

GPUI tracked the offscreen probe budget already spent for the directory revision. Scrolling could probe newly visible entries while preserving that total. In zgui, a viewport-only pass records its own zero offscreen budget as the coverage for the entire revision as soon as it starts. The next scroll compares that zero with the configured budget and can start another full pass. [GPUI budget accounting][old-budget] · [Scroll scheduling][scroll] · [Viewport-only budget][zero-budget] · [Completed coverage][complete]

In the 700-directory fixture, the initial pass had already queued the default allowance of 256 offscreen entries. Scrolling to row 420 queued **16 visible and 0 offscreen**. Moving one row farther queued **16 visible and 256 offscreen**. These counts describe queue admissions. The offscreen entries in the second queue may be different files.

There is a separate delay in delivering results. The GPUI scheduler refilled worker slots as batches finished and could flush a completed viewport batch immediately under a bounded budget. The zgui worker awaits every batch in a group before sending any results from that group. A slow offscreen batch can therefore hold back metadata already available for visible rows. This dependency is visible in the worker code. [GPUI completion handling][old-batches] · [zgui batch delivery][batches]

## 4. Watcher updates and live child-count limits reuse stale coverage

GPUI cleared the directory's enrichment state when the watcher applied changes and refreshed the current directory when the child-count limit changed. In zgui the watcher replaces the snapshot under the same navigation revision. A completed pass can still satisfy the scheduler's coverage check. Changing the child-count limit also leaves that coverage in place. [GPUI watcher][old-watch] · [GPUI preference handling][old-limit] · [Watcher reconciliation][watch] · [Coverage check][coverage] · [Live preferences][preferences]

- **New folder.** With 40 folders sorted by size and full metadata coverage recorded, creating a 41st folder on disk delivered a real watcher event. The folder appeared as row 41, its child count was missing, and the scheduler queued zero new probes even when invoked again.
- **Raised limit.** A folder with three children initially showed a truncated count of one under a limit of one. Raising the limit to four during the same visit queued zero new probes. The count stayed at one with the truncation flag set.

## 5. Selection work grows with directory size, and history retains row keys

- **Select all.** GPUI represented a contiguous browser selection by its endpoints once the row index existed. On a 50,000-row directory model with that index already built, zgui's `Ctrl+A` made **50,002 calls to `Row::key`** and stored all 50,000 keys as an explicit set. [GPUI range selection][old-select] · [zgui select all][select-all]
- **Single-item details.** GPUI looked up one selected file by path. The zgui details panel calls `Tab::selected`, which scans every projected row. Retrieving one selected item in the same 50,000-row model made **50,000 calls to `Row::key`**. [GPUI details lookup][old-details] · [Details panel][details] · [Selected-row lookup][selected]
- **Drag selection.** For an ordinary rectangular selection in list view, GPUI stored the contiguous range. The zgui pointer handler collects every hit index, builds a vector of keys, and clones those keys into the selection on each drag update. The work per update grows with the number of rows under the rectangle. [GPUI list selection][old-marquee] · [zgui drag handler][marquee]
- **Back/forward history.** GPUI compacted a range selection before saving the visit. zgui still uses a shared range for Shift selection, but stores the visit with its full row index attached. After selecting two adjacent rows and entering an empty directory, the active index had zero keys and the previous visit still retained **50,000 keys**. [GPUI history compaction][old-history] · [Shift selection][shift] · [Saving the view][save] · [Navigation history][history]

## 6. Opening a window starts Settings diagnostics

GPUI created the Settings view on first opening Settings. The zgui file browser and picker construct it during window initialization. In all four headless browser fixtures, opening the window submitted both the Baloo tag-backend check and the external-thumbnailer check before anyone opened Settings. These are background tasks launched per window. [GPUI Settings lifecycle][old-settings] · [Window initialization][window] · [Settings probes][probes]

The external-thumbnailer feature arrived after the migration and inherited this startup behavior. In the profiled revision, its diagnostic scanned XDG `.thumbnailer` definitions and checked Bubblewrap availability on Linux even though external thumbnailers were disabled by default. [Thumbnailer feature commit][thumbnailer-commit] · [Diagnostic implementation][diagnostic] · [Default preference][default]

[old-table]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/navigation/view.rs#L780
[old-partial]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui.rs#L1294
[old-refresh-test]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/tests.rs#L1617
[partials]: ../../../bin/files/src/pages/workspace/navigation/tabs.rs#L1108
[file-body]: ../../../bin/files/src/pages/workspace/shell/view.rs#L1094
[pruning]: ../../../bin/files/src/pages/workspace/projection/rows.rs#L428
[old-sort]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui.rs#L724
[old-update]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/navigation/enrichment.rs#L843
[project]: ../../../bin/files/src/pages/workspace/projection/rows.rs#L272
[backing]: ../../../bin/files/src/pages/workspace/projection/rows.rs#L401
[reproject]: ../../../bin/files/src/pages/workspace/navigation/enrichment.rs#L482
[old-budget]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/navigation/enrichment.rs#L374
[scroll]: ../../../bin/files/src/pages/workspace/navigation/enrichment.rs#L175
[zero-budget]: ../../../bin/files/src/pages/workspace/navigation/enrichment.rs#L267
[complete]: ../../../bin/files/src/pages/workspace/navigation/enrichment.rs#L502
[old-batches]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/navigation/enrichment.rs#L485
[batches]: ../../../bin/files/src/pages/workspace/navigation/enrichment.rs#L388
[old-watch]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/navigation/watching.rs#L197
[old-limit]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/workflows/settings.rs#L142
[watch]: ../../../bin/files/src/pages/workspace/navigation/tabs.rs#L1320
[coverage]: ../../../bin/files/src/pages/workspace/navigation/enrichment.rs#L273
[preferences]: ../../../bin/files/src/pages/workspace/shell/browser.rs#L495
[old-select]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/navigation/selection.rs#L515
[select-all]: ../../../bin/files/src/pages/workspace/shell/keyboard.rs#L561
[old-details]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/surfaces/preview.rs#L583
[details]: ../../../bin/files/src/pages/workspace/panes/inspection/details.rs#L745
[selected]: ../../../bin/files/src/pages/workspace/state/model.rs#L228
[old-marquee]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/surfaces/marquee.rs#L442
[marquee]: ../../../bin/files/src/pages/workspace/panes/marquee.rs#L413
[old-history]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/navigation/routing.rs#L159
[shift]: ../../../bin/files/src/pages/workspace/shell/keyboard.rs#L524
[save]: ../../../bin/files/src/pages/workspace/projection/rows.rs#L625
[history]: ../../../bin/files/src/entities/location/model/navigation.rs#L454
[old-settings]: https://github.com/GanDesktop/gds/blob/5fc77a86f9707ae7ecabde75767cb114f19d10b0/bin/files/src/pages/workspace/ui/workflows/settings.rs#L21
[window]: ../../../bin/files/src/pages/workspace/shell/browser.rs#L174
[probes]: ../../../bin/files/src/widgets/settings/ui.rs#L76
[thumbnailer-commit]: https://github.com/GanDesktop/gds/commit/e40ac34269cd092b1463d04b8a6d43c4b79bee88
[diagnostic]: ../../../src/service/file_inspection/thumbnail/external.rs#L125
[default]: https://github.com/GanDesktop/gds/blob/e35b6dace5c8da013148c354dd85add8dee84e61/bin/files/src/entities/preferences/model.rs#L327
