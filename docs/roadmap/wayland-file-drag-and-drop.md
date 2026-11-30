# Wayland file drag and drop: remaining desktop verification

Native source offers, directory drop targets and sandbox file transfers are implemented. The remaining work is the cross-desktop matrix below and a chooser for the Wayland `ASK` action. [Files drag handling](../apps/files/README.md#wayland-file-drag-and-drop) · [Protocol coverage](../apps/files/freedesktop-compliance.md)

## Desktop acceptance

The following cases remain to be verified on native Wayland. Exercise two separate GDS windows, then test both directions with Nautilus and with Dolphin. Record the guest desktop and application versions alongside the results. [VM E2E coverage](../development/vm-e2e.md#coverage-and-migration)

| Case | Evidence of success |
| --- | --- |
| Copy a multi-selection, including spaces, a literal `%`, and a non-UTF-8 filename | The destination has the exact names and contents. The source and the pre-existing clipboard selection are intact. |
| Press Esc during a drag, or cancel a name conflict | The source remains intact. The destination contains no extra copy or overwritten file. |
| Move a local file, then exercise a multi-file move with a failure | A successful move creates one destination and removes the source once. On partial failure, untransferred files remain at their source and the offer receives no whole-batch success acknowledgement. |
| Drag inside one Files window | Folder and tab hover still work. Default move and Ctrl-copy each submit one operation. Dropping on the terminal inserts paths. |

Use QEMU for the press, cross-window motion, and release so the compositor issues a genuine grab serial. Use AT-SPI to identify file rows, targets, and conflict dialogs. The guest currently reports window-relative bounds, while QEMU consumes screen coordinates. Map each visible window to the guest screen before injecting the gesture. Check file names and contents independently over SSH.
