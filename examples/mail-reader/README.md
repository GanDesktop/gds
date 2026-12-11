# GDS Mail sample mailbox

From the repository root, start a temporary IMAP/SMTP mailbox with five sample messages and open it in a separate GDS Mail window.

```sh
examples/mail-reader/transport/local-demo.sh
```

Send a message to **reader@localhost**, refresh the inbox, and open the returned message. GreenMail listens on loopback. Closing the client stops the fixture and removes its temporary mailbox. The first run prepares the Nix environment, builds the mail client and downloads the fixture's checksum-verified GreenMail JAR. [Transport setup and checks](transport/README.md)

To inspect an EML with the regular application, run the following command.

```sh
bin/mail/run.sh --new-instance examples/mail-reader/parity/receipt.eml
```

The Cargo example can also open its bundled samples when no account is configured. Run `examples/mail-reader/run.sh` to start it. Both entry points share the MIME reader and draw the original HTML with Blitz in the application process. Select **Reading mode → Simplified** for theme-aware formatting or **Text** for the sender's plain-text alternative. A message containing only HTML has an extracted text view. The reader resolves embedded CID images locally and sends link activations to the desktop client. [GDS Mail](../../bin/mail/README.md) · [中文技术说明](technical-findings.zh-CN.md)

## Rendering fixtures

The receipt, newsletter and technical reply have recorded measurements from Thunderbird, Evolution and KMail. The invoice and ticket provide additional table and CID image fixtures. Compare the same original EML in the installed GDS window and reference client at the same **message viewport** width. [Reference measurements and probes](parity/README.md) · [GDS reader checks](../../docs/apps/mail/reader-verification.md)
