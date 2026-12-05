# GDS Mail release measurements

## Historical reference run

The measurements in this report predate the switch to a single in-process reader. Use a fresh run with a current package for startup, memory and size comparisons.

Debian 13.8 amd64, kernel 7.2.3, Ryzen 9 7900 with 24 logical CPUs, Sway 1.10.1, a 1440 × 900 headless output and Mesa 25.0.7 lavapipe software Vulkan. The machine was shared. The installed package was `gds-mail 0.0.5-2~debian13`, built from `ac6f389e`, SHA-256 `f1c7195efad27850b3da56a4d0011728970a3e3b8dffe7d28ab36c4152d30109`.

| Measured operation | Samples | P50 | P95 |
| --- | ---: | ---: | ---: |
| Fresh app and viewer processes to visible cached HTML | 20 | 488.14 ms | 504.99 ms |
| Switch to another message with the same viewer alive | 40 | 81.99 ms | 83.26 ms |
| Scroll a 300-paragraph email three wheel ticks to changed pixels | 8 | 32.98 ms | 48.76 ms |
| Start the search CLI, search 100,000 indexed headers and return the correct match | 30 | 8.17 ms | 9.93 ms |

Cold-process measurements retain the operating system page cache. The reader tests include the compositor and screenshot probe. They use an isolated, prepopulated mailbox. Each switch must display the marker belonging to the new message. The long email reached its unique end marker. Differences in graphics driver, scale, machine load, corpus or remote mailbox latency warrant a separate run.

The search corpus uses independently permuted dates and subjects. An explicit rebuild followed by the first search took 184.47 s and produced a 139,726,848-byte SQLite database. Each subsequent query started a new CLI process and returned exactly the expected subject and UID. These measurements cover local headers. Downloading and indexing full messages requires a different corpus.

The 57 process-tree memory samples peaked at 639.9 MiB RSS and 549.1 MiB PSS. PSS apportions shared pages across processes. Median steady-state PSS was 534.8 MiB. Closing the window released all six observed processes in 64.94 ms. The package download was 51,404,276 bytes, with Debian Installed-Size of 193,668 KiB. These totals include the 85,477,992-byte stripped client and the historical standalone reader. System libraries, the graphics stack and the user's mail profile have separate storage costs.

## Selection recording

The virtual pointer dragged through a rendered paragraph during a 60 fps lossless FFV1 recording. Among the 143 captured frames the selection had 51 distinct appearances. Two stationary, text-bearing regions covered the subject and an unselected paragraph. Each matched its first frame pixel for pixel. Both had zero blank frames. This result covers those sampled regions during that drag.

## Revision 4 after the workspace redesign

The same harness ran on this reference machine with the installed `0.0.5-4~debian13` package. The filesystem was warm and system load was shared. Cold process startup to cached HTML took 504.76 ms at P50 and 522.38 ms at P95 (20 samples). Switching between cached messages in the same client and viewer took 82.20 / 98.37 ms (40 samples). The eight long-message scroll observations took 32.67 / 33.30 ms. Searching the 100,000 indexed headers from a new CLI process took 8.72 / 9.99 ms across 30 queries, including result checks. Rebuilding the index and running the first search took 162.85 seconds, with a 139,751,424-byte database.

The 60 fps drag recording contained 144 frames and 52 distinct selection appearances. The stationary subject and unselected body region each had zero changed pixels. Peak summed RSS was 620.0 MiB and peak summed PSS was 533.8 MiB across 57 samples. All six observed processes exited within 64.86 ms of close. [Package sizes and digest](release.md#verified-debian-13-amd64-candidate)

## Repeat

Run the release check with `--benchmark` and an empty artifact directory. The reader generates the corpus, measures the installed application, records package and environment details, and writes raw latency, memory, scroll and frame CSVs, an FFV1 recording and a memory chart. The search runner writes every latency, both quantiles and the database size to JSON. Keep the recording, measurements and package digest together when comparing release candidates. [Build and test commands](release.md#reproduce-the-installation-tests)
