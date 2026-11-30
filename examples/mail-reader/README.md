# GDS Mail

The sample launcher for [GDS Mail](../../bin/mail/README.md), a Linux desktop client with a native Rust/zgui inbox and composer, real IMAP and SMTP, and Servo 0.8.0 for HTML messages. The example and the formal binary share the application and the renderer. The embedded viewer has been tested on x86-64 Linux.

[中文技术验证总结](technical-findings.zh-CN.md)

## Try the complete flow

Run from the GDS worktree with Nix available.

```sh
examples/mail-reader/transport/local-demo.sh
```

The launcher starts a private loopback GreenMail server, delivers five samples over SMTP and opens the inbox in a separate instance of the regular GDS Mail application. An already running client can keep its own account open. Select **Compose**, send a message to **reader@localhost**, then select **Get mail**. The newsletter opens with its own styles. Click a web link in the message to open it in the desktop’s default browser. A mail address opens the GDS composer. Choose **Message links** in the reader menu to inspect or copy a destination. Choose **Reading mode → Original** to see the sender’s layout in the same window. Use the wheel or Page Down to read further. Drag across text and press Ctrl+C to copy the selection. **Simplified** gives a theme-aware native reading view. The **Text** view exposes the plain-text alternative or extracted text.

The local mailbox is temporary and closes with the application. On first use Nix prepares the build environment, the fixture obtains the verified GreenMail JAR, and Cargo builds the client and its Servo 0.8.0 viewer. For a real password-enabled account, supply the IMAP and SMTP environment variables and launch `examples/mail-reader/run.sh`. Use the same launcher with one or more EML paths to read files. [Account configuration, limits and protocol tests](transport/README.md)

## How a message reaches the screen

1. The Rust host calls the IMAP/SMTP worker off the UI thread. IMAP reads the newest 20 messages with `BODY.PEEK[]`. SMTP submits a `multipart/alternative` message to its To, Cc and Bcc envelope recipients. The native composer generates both bodies from its text input. The CLI also accepts an authored HTML alternative.
2. The MIME decoder chooses the body in `multipart/alternative` and resolves the root of `multipart/related`. The document builder preserves HTML tables, author selectors, CSS declarations and media queries, and embeds validated message-local raster images referenced by CID.
3. One helper runs Servo for the GUI application. Each mounted original has its own WebView and software rendering surface. The native reading pane sends its size, pointer and keyboard input over a private pipe. On repaint the helper returns a PNG of the current viewport. The inbox decodes it off the UI thread and updates a persistent GPU texture once the frame is ready. The GUI starts the helper during application startup, alongside the initial window and inbox load. Switching display modes or composing a reply keeps that document, its selection and its scroll position. Switching messages or changing the remote-image policy creates a fresh WebView on the same engine. The host routes frames and interactions to their owning documents. Closing a reader releases its WebView. Exiting the application releases the helper.
4. The mail document disables scripts, forms, embedded browsing contexts, automatic navigation, external CSS and downloadable fonts. External images require an explicit action for each message. The WebView intercepts anchor navigation and sends an index to the host, which resolves the original destination and opens the browser or composer.

The application currently supports one password-authenticated account, manual refresh, a saved inbox and one persistent draft per configured account profile. OAuth, background IMAP IDLE, general attachment management, signatures and encryption remain outside the verified workflow.

## Rendering comparison

The same MIME receipt, newsletter and technical reply were rendered in GDS, Thunderbird, Evolution and KMail at two message widths. The [measurement report and reproduction commands](parity/README.md) record layout, MIME images and remote-image behavior. [Compare the four 360 CSS px renderings](parity/comparison-360.png).

The comparison uses the pinned standalone Servo distribution. The running inbox builds its own WebView helper from the Servo Rust crate in the dedicated `servo-view` Cargo workspace. On this x86-64 Linux machine the helper at `01e05e2` measured 201,462,328 bytes after stripping symbols from the dev build. This counts the executable alone. For comparison, the standalone shell used for the earlier parity measurements had a 49,428,700-byte download, a 135,541,833-byte executable and a roughly 1.0 GiB Nix closure including shared libraries.

## Reproduce the checks

```sh
examples/mail-reader/transport/local-demo.sh --check -- examples/mail-reader/run.sh
# After running the launcher once, include the live WebView regression test.
GDS_MAIL_SERVO_VIEW="$PWD/target/servo-view/debug/gds-mail-servo-view" \
  nix develop --impure --expr 'import ./examples/mail-reader/servo-view/shell.nix' \
  -c cargo test --locked --example mail-reader --features mail-reader-demo -- --include-ignored
```

Export an inert HTML copy of the message, or drive a configured account through the same transport as the GUI.

```sh
examples/mail-reader/run.sh --export-html examples/mail-reader/parity/receipt.eml > receipt.html
examples/mail-reader/run.sh send --to reader@localhost --subject Test --body-file body.txt --html-file body.html
examples/mail-reader/run.sh receive > newest.eml
```
