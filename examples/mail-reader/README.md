# GDS Mail Sample Mailbox

Run any of the local sample entry points from the repository root:

```sh
# Temporary loopback GreenMail IMAP/SMTP mailbox seeded with sample messages:
examples/mail-reader/transport/local-demo.sh

# Open a single local EML fixture directly in GDS Mail:
bin/mail/run.sh --new-instance examples/mail-reader/parity/receipt.eml

# Launch the standalone mail-reader Cargo example with bundled fixtures:
examples/mail-reader/run.sh
```

See [GDS Mail](../../bin/mail/README.md).
