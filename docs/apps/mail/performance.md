# GDS Mail release measurements

## Reference run

Debian 13.8 amd64, kernel 7.2.3, Ryzen 9 7900 with 24 logical CPUs, Sway 1.10.1, a 1440 × 900 headless output and Mesa 25.0.7 lavapipe software Vulkan. The machine was shared. The installed package was `gds-mail 0.0.5-2~debian13`, built from `ac6f389e`, SHA-256 `f1c7195efad27850b3da56a4d0011728970a3e3b8dffe7d28ab36c4152d30109`.

| Measured operation | Samples | P50 | P95 |
| --- | ---: | ---: | ---: |
| Fresh app and viewer processes to visible cached HTML | 20 | 488.14 ms | 504.99 ms |
| Switch to another message with the same viewer alive | 40 | 81.99 ms | 83.26 ms |
| Scroll a 300-paragraph email three wheel ticks to changed pixels | 8 | 32.98 ms | 48.76 ms |
| Start the search CLI, search 100,000 indexed headers and return the correct match | 30 | 8.17 ms | 9.93 ms |

Cold-process measurements retain the operating system page cache. The reader tests include the compositor and screenshot probe. They use an isolated, prepopulated mailbox. Each switch must display the marker belonging to the new message. The long email reached its unique end marker. Differences in graphics driver, scale, machine load, corpus or remote mailbox latency warrant a separate run.

The search corpus uses independently permuted dates and subjects. An explicit rebuild followed by the first search took 184.47 s and produced a 139,726,848-byte SQLite database. Each subsequent query started a new CLI process and returned exactly the expected subject and UID. These measurements cover local headers. Downloading and indexing full messages requires a different corpus.

The 57 process-tree memory samples peaked at 639.9 MiB RSS and 549.1 MiB PSS. PSS apportions shared pages across processes. Median steady-state PSS was 534.8 MiB. Closing the window released all six observed processes in 64.94 ms. The package download was 51,404,276 bytes, with Debian Installed-Size of 193,668 KiB. The stripped client was 85,477,992 bytes and its Servo viewer 109,910,000 bytes. System libraries, the graphics stack and the user's mail profile have separate storage costs.

## Selection recording

The virtual pointer dragged through a rendered paragraph during a 60 fps lossless FFV1 recording. Among the 143 captured frames the selection had 51 distinct appearances. Two stationary, text-bearing regions covered the subject and an unselected paragraph. Each matched its first frame pixel for pixel. Both had zero blank frames. This result covers those sampled regions during that drag.

## Repeat

Run the release check with `--benchmark` and an empty artifact directory. The reader generates the corpus, measures the installed executables, records package and environment details, and writes raw latency, memory, scroll and frame CSVs, an FFV1 recording and a memory chart. The search runner writes every latency, both quantiles and the database size to JSON. Keep the recording, measurements and package digest together when comparing release candidates. [Build and test commands](release.md#reproduce-the-installation-tests)
