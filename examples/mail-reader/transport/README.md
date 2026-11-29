# Mail transport demo

From the worktree root, launch a private mailbox and the desktop reader with one command:

```sh
examples/mail-reader/transport/local-demo.sh
```

The launcher starts GreenMail on two dynamically selected loopback ports and submits five sample messages over SMTP. The latest is the rich HTML newsletter **河岸周报 · 入冬前的迁飞记录** from **河岸观测站**. Send a message to **reader@localhost** and refresh the inbox to see it return. Each launch creates a fresh account and random password. Closing the application stops the fixture and discards its temporary server and client data.

The script uses Python 3 and Java 11 or newer. When either executable is missing, the script obtains Python and a Java runtime from the project's locked Nix packages. The first launch downloads GreenMail 2.1.15 from Maven Central, verifies its pinned SHA-256 and caches the JAR under `$XDG_CACHE_HOME/gds-mail-demo/` (default `~/.cache/gds-mail-demo/`). An existing copy can be supplied with `GDS_MAIL_GREENMAIL_JAR`. [GreenMail standalone](https://greenmail-mail-test.github.io/greenmail/#deploy_standalone) · [Maven artifact](https://repo.maven.apache.org/maven2/com/icegreen/greenmail-standalone/2.1.15/)

## Repeatable checks

```sh
examples/mail-reader/transport/local-demo.sh --check
examples/mail-reader/transport/local-demo.sh --check -- examples/mail-reader/run.sh
examples/mail-reader/transport/local-demo.sh -- path/to/mail-reader receive > received.eml
```

`--check` runs two local mail servers. GreenMail checks implicit TLS, Chinese UTF-8 encoded subject and sender headers, MIME alternatives, unread flags, bounded reads, invalid addresses and rejected credentials or certificates. Its cleartext listeners also verify refusal when STARTTLS is unavailable.

maddy exercises successful STARTTLS upgrades with the same temporary trusted certificate. Its SMTP listener advertises STARTTLS and withholds AUTH until the upgrade. Its IMAP listener advertises STARTTLS and LOGINDISABLED before the handshake. The check verifies rejection of an incorrect password after each upgrade, authenticated submission, and retrieval of the same Chinese multipart message. Both listeners use dynamically allocated loopback ports corresponding to the submission (587) and IMAP (143) protocols. The configuration delivers only to the disposable local mailbox. [maddy SMTP submission](https://maddy.email/reference/endpoints/smtp/) · [maddy IMAP](https://maddy.email/reference/endpoints/imap/)

The launcher supplies maddy and OpenSSL from the locked Nix packages if missing in check mode. Append a client command after `--check --` to exercise the public Rust send and receive commands against both servers.

## Connect an account

The reader detects incoming and outgoing settings independently. Set the appropriate environment variables before running the desktop client or its `send`/`receive` commands. Use credentials issued for a mail client by the provider, supplied in the process environment.

| Variable | Meaning |
| --- | --- |
| `GDS_MAIL_IMAP_HOST`, `GDS_MAIL_SMTP_HOST` | Required server hostname for each enabled transport. |
| `GDS_MAIL_IMAP_SECURITY`, `GDS_MAIL_SMTP_SECURITY` | `tls` (default, TLS at connect), `starttls` (required upgrade) or `plain-local` (loopback literal or localhost). TLS verifies the certificate chain and hostname. |
| `GDS_MAIL_IMAP_PORT`, `GDS_MAIL_SMTP_PORT` | Optional port override. Defaults are IMAP 993/143/143 and SMTP 465/587/25 in the mode order above. |
| `GDS_MAIL_USER`, `GDS_MAIL_PASSWORD` | Shared login. `GDS_MAIL_IMAP_USER`, `GDS_MAIL_IMAP_PASSWORD`, `GDS_MAIL_SMTP_USER`, and `GDS_MAIL_SMTP_PASSWORD` override individual settings. |
| `GDS_MAIL_FROM` | Sender address. Defaults to the SMTP username. |
| `GDS_MAIL_PYTHON` | Optional path to a Python 3 interpreter. |

The client uses password authentication and explicit refresh. INBOX is opened read-only. Fetching resolves the newest 20 sequence positions to message UIDs, then retrieves bodies with `BODY.PEEK[]`. Results are capped at 8 MiB per message and 16 MiB per refresh. Oversized messages and messages removed during this window are skipped. Compose accepts comma-separated To, Cc and Bcc addresses, a subject, a plain body and an optional HTML alternative. Plain-authored drafts receive an escaped HTML alternative. A successful submission means the SMTP server accepted the message.
