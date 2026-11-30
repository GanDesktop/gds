# Mail provider interoperability

[简体中文](i18n/zh-CN/providers.md)

Reviewed on 2026-11-30 for **GDS Mail 0.0.5 on Linux**. GreenMail, maddy and Stalwart ran locally with disposable mailboxes. For hosted providers, the table records client presets, provider guidance and local test coverage. External accounts still require an authorized test. SMTP acceptance, delivery to the recipient and a single copy in Sent are separate checks.

| Service and environment | Authentication | Receiving and sending | Sent copy | Limits and evidence |
| --- | --- | --- | --- | --- |
| GreenMail 2.1.15, local server | Test mailbox password, IMAP and SMTP over implicit TLS | GDS sent Chinese subjects and plain-text/HTML alternatives. IMAP returned the message, and the client reopened its original MIME offline. | With client-side filing enabled, an independent IMAP session compared the single Sent copy byte for byte. Losing the APPEND reply and reconciling still left one copy. | Both protocols rejected expired and wrong-host certificates before authentication. GreenMail's SMTP behavior with an empty envelope sender is covered separately by the receipts fixture. [Transport tests](../../../examples/mail-reader/transport/README.md) · [Sent tests](../../../bin/mail/tests/outbox.py) |
| maddy 0.9.6, local server | IMAP LOGIN and SMTP AUTH after STARTTLS | GDS submitted a message, retrieved it over IMAP and reopened the same MIME offline. | The test left filing unconfigured. SMTP returned 250 and the archive operation stayed pending. | This run covered STARTTLS. A separate loopback fixture checked refusal when a required upgrade was unavailable. [maddy fixture](../../../examples/mail-reader/transport/starttls.py) |
| Stalwart 0.15.5, local server | Two private accounts using JMAP Session and HTTP Basic on loopback | One account submitted via EmailSubmission/set and the other received the original MIME. A read-only shared mailbox permitted reading and rejected submission. | Checked the original Email object and Message-ID in Sent after submission. GDS uses the JMAP mailbox roles. | Tested multiple mailbox memberships, expired cursor recovery and cached offline reads. Production HTTPS, bearer issuance and cross-origin endpoints were outside this run. [Stalwart fixture](../../../bin/mail/tests/jmap.py) |
| Gmail personal / Google Workspace, production unverified | Desktop OAuth registration, XOAUTH2 and the mail scope. App passwords require two-step verification and an eligible account. | Google preset available. A private issuer and GreenMail exercised browser authorization, token rotation and delivery. The native window and a local IMAP extension server verified archiving removes the Inbox label and retains All Mail and other labels. | Google documents that Gmail SMTP saves a copy automatically. New Google profiles default to server-managed Sent and retain explicit overrides. Local window tests counted one copy with both server and client filing. Hosted accounts still need a count. | Workspace administrators can restrict access. Personal and managed accounts need separate results. [Google XOAUTH2](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol) · [Sent behavior](https://support.google.com/mail/answer/78892) · [App-password eligibility](https://support.google.com/accounts/answer/185833) |
| Outlook.com personal, production unverified | Public desktop client, consumers tenant and OAuth2. Enable IMAP in Outlook.com settings. | The preset uses outlook.office365.com:993 with TLS and smtp-mail.outlook.com:587 with STARTTLS. The host selection has a unit test. | Automatic filing, the folder name and the copy count still require a real mailbox. | Microsoft documents a distinct submission host for personal accounts. Authentication, receipt and submission still need a personal-account test. [Outlook.com settings](https://support.microsoft.com/en-us/outlook/pop-imap-and-smtp-settings-for-outlook-com) |
| Microsoft 365 / Exchange Online organization, production unverified | Organizations or tenant UUID, delegated IMAP/SMTP OAuth. Tenant and mailbox policy govern SMTP AUTH. | Organizational SMTP preset uses smtp.office365.com:587 with STARTTLS. A private Graph v1.0 emulator verified read/send, throttling, shared mailboxes and delegated submission. | Production SMTP filing is unverified. The Graph fixture checked acceptance and the Sent copy. Shared mailbox copy ownership still needs a tenant test. | Graph 202 reports acceptance. Delivery requires a check at the recipient. The GDS Graph transport targets the global commercial cloud. On-premises Exchange remains unverified. [Protocol permissions](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth) · [SMTP AUTH policy](https://learn.microsoft.com/en-us/exchange/clients-and-mobile-in-exchange-online/authenticated-client-smtp-submission) · [Graph sendMail](https://learn.microsoft.com/en-us/graph/api/user-sendmail?view=graph-rest-1.0) |
| Exchange Server Subscription Edition, production unverified | Explicit HTTPS EWS endpoint with IIS Basic already enabled by the administrator. | A private SOAP service and the native window verified personal/shared folders, per-folder cursors, MIME readback, read status and delegated submission. | The fixture checked one Sent copy after SendAndSaveCopy and an independent recipient. | Windows integrated authentication and hybrid modern authentication remain outside this implementation. A target server is required to verify delegation and interoperability. [EWS setup and acceptance](../../../bin/mail/README.md#本地-exchange-server-与-ews) |
| QQ personal mail, production unverified | Enable third-party access in webmail and enter a QQ authorization code. | Built-in imap.qq.com:993 and smtp.qq.com:465 over implicit TLS. Public TLS checks passed. Account delivery remains unverified. | Sent mapping, automatic filing and copy count are unverified. | GDS includes setup and expired-code help. This row covers personal QQ mail. [QQ Mail help](https://service.mail.qq.com/detail/0/75) · [Third-party client setup](https://consumer.huawei.com/cn/support/content/zh-cn16108643/) · [Preset source](https://autoconfig.thunderbird.net/v1.1/qq.com) |
| NetEase 163 personal, production unverified | Enable client protocols and generate a client authorization password in webmail. | Built-in imap.163.com:993 and smtp.163.com:465 over implicit TLS. Public TLS checks passed. Account delivery remains unverified. | Mapping and actual copy count are unverified. | Use the official settings for the account's domain. [Client settings](https://help.mail.126.com/faq.do?categoryID=90&m=list) · [Authorization passwords](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac286624f309a1a7089) · [Preset source](https://autoconfig.thunderbird.net/v1.1/163.com) |
| NetEase 126 personal, production unverified | Use the client authorization password for the 126 account. | Built-in imap.126.com:993 and smtp.126.com:465 over implicit TLS. Public TLS checks passed. Account delivery remains unverified. | Mapping and actual copy count are unverified. | Select server settings for the 126 domain and record its results separately from 163. [Client settings](https://help.mail.126.com/faq.do?categoryID=90&m=list) · [Preset source](https://autoconfig.thunderbird.net/v1.1/126.com) |

## Public endpoints and account authorization

On 2026-11-30 the native client negotiated TLS 1.3 and verified the certificate chain and hostname of all six public QQ, NetEase 163 and NetEase 126 IMAP/SMTP endpoints listed above. This check used no credentials. HTTPS autoconfig and DNS discovery returned no candidates for these three domains on the reference network. Their bundled presets resolve the published servers locally.

The same network reached the Gmail and Outlook IMAP endpoints over TLS 1.3. Two checks each of Gmail SMTP on port 465 and the personal and organizational Microsoft SMTP hosts on port 587 timed out before a verified TLS session. This records the reference network observation. Account policy and authentication remained untested.

NetEase's example sends IMAP ID after login. When the server advertises ID, GDS identifies itself by its own product name and build version. The private protocol fixture verified authentication order, encryption, capability changes, optional command refusal and connection loss. The two hosted NetEase domains still need separate authenticated delivery tests. [NetEase example](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2eda07326646e6eb0) · [RFC 2971](https://www.rfc-editor.org/rfc/rfc2971.txt)

Google sign-in verifies the primary address with the existing mail scope. Enable the Gmail API on the registration project. Microsoft IMAP sign-in validates the principal, tenant, nonce and application. Reauthorization of a bound profile must match the saved subject. A private browser test included choosing the wrong user who still had delegated access. The SMTP policy test retained IMAP and drafts when submission was disabled and delivered once after the policy was repaired. [Google profile API](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users/getProfile) · [Microsoft identity claims](https://learn.microsoft.com/en-us/entra/identity-platform/id-token-claims-reference) · [Account binding test](../../../bin/mail/tests/oauth_binding.py) · [SMTP policy test](../../../bin/mail/tests/smtp_policy.py)

The private Exchange tests exercised two service failures. Graph honored the Retry-After deadline across processes after a 503 during submission. Once the service recovered, checking Sent confirmed the message and the independent recipient had one copy. EWS recognized server-busy and Send As errors in both SOAP fault and operation responses. [Graph service availability](https://learn.microsoft.com/en-us/graph/best-practices-concept) · [EWS throttling](https://learn.microsoft.com/en-us/exchange/client-developer/exchange-web-services/ews-throttling-in-exchange)

## Reproduce the local tests

Mail-related pull requests run the fast GreenMail and maddy tests. The native package workflow also covers changes to the shared UI, dependencies and packaging. For those pull requests, pushes to main and manual runs, it builds the client and Servo from the selected revision. A separate job installs that package, verifies both executables and Cargo lockfiles, and receives an HTML message on a private Wayland desktop. The regression looks for the renderer child, a single application window and both colors from the HTML body. Locally run `bash bin/mail/tests/ci/protocol.sh` for the fast job or pass a matching Debian package for the installed-client tests. [Native package workflow](../../../.github/workflows/mail-native.yml) · [Protocol workflow](../../../.github/workflows/mail-protocol.yml) · [Installed reader test](../../../bin/mail/tests/ci/packaged_reader.py)

From the repository root, open the mail desktop fixture shell. These commands use temporary accounts and loopback servers. Set `GDS_MAIL_GREENMAIL_JAR` to reuse an existing GreenMail 2.1.15 download. On a distribution with the test dependencies, `client` can also point to the installed executable.

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix'
cargo build --locked --features mail --bin gds-mail
client="$(realpath "${CARGO_TARGET_DIR:-target}/debug/gds-mail")"

examples/mail-reader/transport/local-demo.sh --check -- "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/outbox.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/automatic_sync.py "$client"

# Put Stalwart 0.15.5 on PATH or set STALWART_BIN to its executable.
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/jmap.py "$client"
```

The automatic sync test disconnects one account while the other continues receiving. It checks IDLE-to-poll fallback, backoff and notification deduplication after reconnect. Cancelling a slow folder leaves its cursor at UID 21. Re-authentication fills the gap through UID 65. With the private Secret Service stopped, both accounts pause for authentication on restart. Reopening the same keyring and retrying recovers both without duplicate notifications. The packaged Servo reader has its own GUI regression. [Sync test](../../../bin/mail/tests/automatic_sync.py) · [Packaged reader measurements](performance.md)

The following local emulators run in the same shell with Firefox available. They do not log in to Google or Microsoft.

```sh
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/oauth.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/oauth_binding.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/smtp_policy.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/imap_id.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/gmail_archive.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/gmail_archive_gui.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/sent_copies.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/provider_delivery_fixture.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/labels.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/graph.py "$client"
```

For an authorized hosted mailbox, record the client version, account type, authentication and TLS mode, matching Message-ID at both ends, number of copies in webmail Sent and the step at which any failure occurred. Omit addresses and credentials from public records.

## Observe one submission in authorized test accounts

Obtain the UUID of an existing test submission from the sender's outbox. Select two distinct enabled test profiles and the sender's actual Sent folder. The command pages through the recipient Inbox and sender Sent folder and checks matching original MIME messages against the frozen Message-ID. Reruns only read remote mail. Reports omit addresses, subjects, raw MIME and credentials. Verify browser consent and revocation, webmail Sent and shared mailbox ownership separately.

```sh
python3 -B bin/mail/tests/provider_delivery.py "$client" --data-home "$TEST_XDG_DATA_HOME" \
  --sender "$SENDER_UUID" --recipient "$RECIPIENT_UUID" --item "$OUTBOX_UUID" \
  --sent-folder "$SENT_FOLDER"
```
