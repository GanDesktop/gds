# GDS Mail

A Linux desktop mail prototype with a native Rust/zgui inbox and composer, real IMAP and SMTP, and Servo 0.8.0 for HTML messages. The example has its own Cargo feature and runtime. The supplied Servo package targets x86-64 Linux.

## Try the complete flow

Run from the GDS worktree with Nix available.

```sh
examples/mail-reader/transport/local-demo.sh
```

The launcher starts a private loopback GreenMail server, delivers five samples over SMTP and opens the inbox. Select **Compose**, send a message to **reader@localhost**, then select **Get mail**. The newsletter opens with its own styles. Click a web link in the message to open it in the desktop’s default browser. A mail address opens the GDS composer. Click **Message links** to inspect or copy a destination. Choose **Interactive original** for a separate Servo window with the full scrollable, selectable document. Its links use the same desktop and composer actions. **Simplified** gives a theme-aware native reading view. The **Text** view exposes the plain-text alternative or extracted text.

The local mailbox is temporary and closes with the application. On first use Nix obtains the pinned Servo distribution, the fixture obtains the verified GreenMail JAR, and Cargo builds the client. For a real password-enabled account, supply the IMAP and SMTP environment variables and launch `examples/mail-reader/run.sh`. Use the same launcher with one or more EML paths to read files. [Account configuration, limits and protocol tests](transport/README.md)

## How a message reaches the screen

1. The Rust host calls the IMAP/SMTP worker off the UI thread. IMAP reads the newest 20 messages with `BODY.PEEK[]`. SMTP submits a single-recipient `multipart/alternative` message. The native composer generates both bodies from its text input. The CLI also accepts an authored HTML alternative.
2. The MIME decoder chooses the body in `multipart/alternative` and resolves the root of `multipart/related`. The document builder preserves HTML tables, author selectors, CSS declarations and media queries, and embeds validated message-local raster images referenced by CID.
3. Servo runs in a dedicated process with a private temporary document and profile. The inbox shows a Servo-rendered preview of up to 2,048 CSS pixels of the message, laid out for the available reading width. Servo reports the clickable regions from the same layout, including wrapped text and linked images. The interactive reader uses Servo's full document window. Preview generation has a 25-second deadline. The current integration uses Servo's release shell as the renderer host.
4. Script, forms, embedded browsing contexts, automatic navigation, external CSS and downloadable fonts are disabled in the document. External image elements require an explicit action for each message. Author CSS cannot fetch external resources. The host resolves clicks against the allowed destinations from the message. The preview measures links from outside a script-disabled iframe.

The application currently supports one password-authenticated account, explicit refresh and in-memory compose state. OAuth, background IMAP IDLE, persistent folders/drafts, general attachment management, signatures and encryption remain outside the verified workflow.

## Rendering comparison

The same MIME receipt, newsletter and technical reply were rendered in GDS, Thunderbird, Evolution and KMail at two message widths. The [measurement report and reproduction commands](parity/README.md) record layout, MIME images and remote-image behavior. [Compare the four 360 CSS px renderings](parity/comparison-360.png).

The pinned Servo download is 49,428,700 bytes. The patched engine executable measured 135,541,833 bytes on this Linux system. The Nix runtime closure measured about 1.0 GiB including shared libraries. Existing store paths are shared with other applications.

## Reproduce the checks

```sh
examples/mail-reader/transport/local-demo.sh --check -- examples/mail-reader/run.sh
nix develop --impure --expr 'import ./shell.nix' -c cargo test --locked --example mail-reader --features mail-reader-demo
```

Export an inert HTML copy of the message, or drive a configured account through the same transport as the GUI.

```sh
examples/mail-reader/run.sh --export-html examples/mail-reader/parity/receipt.eml > receipt.html
examples/mail-reader/run.sh send --to reader@localhost --subject Test --body-file body.txt --html-file body.html
examples/mail-reader/run.sh receive > newest.eml
```
