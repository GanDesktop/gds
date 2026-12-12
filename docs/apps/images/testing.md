# Images testing

The primary E2E entry point is `just test-images --vm all`, using the shared
[desktop VM framework](../../development/vm-e2e.md). Run `just e2e-prepare all`
and `just e2e-build` first. The VM tests exercise normal `gds-images` binaries
through QEMU keyboard/pointer input and AccessKit/AT-SPI, then verify exported
files, clipboard images/text, and EXIF metadata independently with Pillow and
Wayland clipboard utilities (`wl-paste` / `wl-copy`).

```sh
just e2e-prepare all                    # Once per clean guest baseline
just e2e-build                          # Normal Files + Images builds, no test feature
just test-images --vm all               # All Images workflows on all four Linux guests
just test-images --vm ubuntu            # Single desktop guest
just test-images --vm ubuntu -k I38     # Replay one independent workflow
just test-images --collect-only         # Inspect the workflow matrix without touching a VM
```

## VM workflow coverage (`tests/e2e/test_images.py`)

| Workflow | Contract verified |
| --- | --- |
| `I01` | Gallery navigation (`Left`/`Right`/`Up`/`Down`, filmstrip click), sidebar/inspector toggles, 1:1 zoom |
| `I02`–`I03` | Rotate/flip, undo/redo, atomic save, and reopen persistence with exact Pillow pixel parity |
| `I04` | Copy image to real Wayland desktop clipboard (`image/png`) with exact RGBA pixels |
| `I05` | `--stdin --output --early-exit` capture workflow, save, exit status 0, and untouched source |
| `I06` | Inline rename cancellation (`Tab`) and commit (`Enter`) preserving image contents |
| `I07` | External modification conflict guard blocking silent overwrite on `Ctrl+S` |
| `I08`, `I15`, `I18`, `I27` | Settings navigation, app menu, discard confirmation (`Alt` keytips), right-panel collapse persistence, and Files layout parity |
| `I09`, `I12`, `I33` | Real-pointer crop, crop aspect presets (`1:1`/`Free`), exact numeric crop bounds, non-destructive **Copy Region** to clipboard, and crop/rotate annotation preservation + undo |
| `I10`–`I11`, `I13`–`I14`, `I19`–`I23`, `I25`–`I26`, `I28` | Rectangle, brush, blur live preview, text draft/font family, color wheel & triangle, shared style controls, custom sizes, off-canvas geometry, overlapping draws, number marker sizing/resize, pending-drag cancel, and repeat-delete safety |
| `I16` | Privacy EXIF draft clearing (`Clear Metadata`) surviving pixel-transform export |
| `I17` | Alpha checkerboard display-only setting (screenshot pixel check) without altering clipboard export |
| `I24` | Portal **Open Folder** launching a naturally sorted gallery |
| `I29` | `file://` and RFC 8089 `file:/` URI launches with spaces, `#`, and Unicode filenames |
| `I30` | Live directory watcher adding siblings to the filmstrip, external modify banner + **Reload**, and external delete banner |
| `I32` | **Resize Image** dialog scale/width/height sync, aspect-ratio unlock, undo/redo, and Pillow dimension verification |
| `I34` | **Eyedropper** (`E`) canvas pixel sampling, hex clipboard copy, and tool color adoption |
| `I35` | **Highlighter** (`K`) translucent blend and **Spotlight** (`S`) cutout dimming + undo |
| `I36` | Shape fill modes (`Solid`/`Tint`), dashed strokes, Arrow, Text **Pill** backdrop, **Duplicate** (`Ctrl+D`), and Z-order (`[`/`]`) |
| `I37` | Manual number marker sequence (`Next #`, `+`/`−`, `Reset auto numbering`) and per-object renumbering |
| `I38` | Interactive **Export Image** dialog (`Ctrl+Shift+S`): JPEG format conversion, quality slider, 50% scale resize, **Strip EXIF metadata**, portal save, and intact source verification |
| `I39` | **Move to Trash** (`Ctrl+Delete`) cancel/confirm into isolated Trash, and empty-state **Open from Clipboard** |

Artifacts remain in the printed `target/vm-e2e/run-*` directory on both success
and failure (`results.json`, `results.md`, `junit.xml`, per-case `steps.jsonl`,
screenshots, accessibility snapshots, file manifests, logs, and
`guest-state.tar.gz`).

## Unit and engine integration tests

Unit and integration tests cover deterministic boundaries that VM workflows
cannot schedule or stress directly:

| Area | Scope |
| --- | --- |
| Compositor & spatial transforms | D4 involutions, tile-cached blur gestures, crop clipping, SVG zoom caching, and compositor pixel parity (`src/service/image/`) |
| Edit canvas FSM & history | Hybrid hit testing, group translation/resize, undo/redo across transforms and crops |
| Catalog & directory watch | Natural sorting edge cases, event burst coalescing, full-channel cancellation without hangs |
| Export & metadata engine | EXIF `StripAll` / `PreserveWithEdits`, xattr `user.xdg.tags` preservation, atomic save/CAS conflict checks |
| Preferences & CLI startup | Corrupt TOML fallback, concurrent preference edits, `file://` / `file:/` URI validation |

Run them inside the development shell:

```sh
cargo test --locked --bin gds-images --features images
cargo test --locked --lib --features image-engine service::image
```

On FreeBSD 15.1-RELEASE-p7 (KDE Plasma 6 Wayland without `xdg-desktop-portal`), all 36 non-portal Images workflows (`I01`–`I39` excluding portal-dependent `I24` and `I38`) also pass using a native `x86_64-unknown-freebsd` binary.
