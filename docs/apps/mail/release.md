# GDS Mail on Debian

Builds a Debian 13 amd64 package installing the native `gds-mail` client (in-process Blitz HTML renderer), desktop launcher, MIME associations, and `/usr/share/doc/gds-mail/third-party.json` license inventory.

## Build & Distributor OAuth Registration

```sh
python3 scripts/build-linux-package.py debian --component mail --package-release 1
sudo apt install ./target/deb/debian-trixie-mail/gds-mail_*.deb
```

Optional flags: `--offline-cargo-cache <dir>`, `--cache-dir <dir>`, `--google-oauth-client <path>`, `--microsoft-oauth-client <path>`.

- **Google OAuth**: Pass the distributor's Desktop app JSON (`--google-oauth-client`); installed to `/usr/share/gds-mail/google-oauth.json`. Per-user OAuth tokens remain in the user's desktop keyring.
- **Microsoft Entra OAuth**: Register a public desktop app with redirect `http://127.0.0.1/oauth2/microsoft/common` and delegated Outlook IMAP/SMTP permissions. Pass `{"client_id":"<UUID>"}` via `--microsoft-oauth-client` (installed to `/usr/share/gds-mail/microsoft-oauth.json`; developers may override with `GDS_MAIL_MICROSOFT_OAUTH_FILE`).

## Upgrade, Purge & Verification

- Quit `gds-mail` (including background delivery instances) and back up profile/private keys before upgrading; rollback across schema migrations requires restoring the matching backup.
- Upgrading, removing, or purging the `gds-mail` system package **never deletes** `$XDG_DATA_HOME/gds-mail` (local drafts, queued mail, archives). Users remove local data explicitly via **Accounts** + keyring cleanup + trashing `$XDG_DATA_HOME/gds-mail`.
- Verify clean install, upgrade, and purge/reinstall with:
  ```sh
  python3 bin/mail/tests/release/run.py previous.deb candidate.deb --artifacts /tmp/mail-install-check
  ```
