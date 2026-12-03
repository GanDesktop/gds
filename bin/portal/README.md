# GDS Portal

Independent `xdg-desktop-portal` backend for GDS.

| Aspect | Current behavior |
| --- | --- |
| **Implemented interface** | `org.freedesktop.impl.portal.FileChooser` (open file, open directory, save file). |
| **Picker executable** | Launches `gds-files` from `PATH` by default; override with `--file-chooser <EXEC>`. |
| **Packaging coupling** | Does not hard-depend on `gds-files`; install GDS Files separately to use it as the picker. |

- For installation and NixOS/Home Manager setup, see [Installation, Data & Debug](../../docs/install.md) and [NixOS Portal Setup](../../docs/apps/files/nixos.md#file-chooser-portal).
- For CLI picker arguments and JSON protocol, see [File Picker Reference](../../docs/apps/files/picker.md).
