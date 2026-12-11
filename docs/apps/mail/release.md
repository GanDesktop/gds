# GDS Mail on Debian

The Debian 13 amd64 package installs the native client, desktop launcher and MIME associations. The client renders HTML with Blitz in its own process. The application and its renderer use the repository Cargo.lock.

## Build and install

Run from a clean checkout. The build uses Docker or Podman, compiles the client with Cargo's release profile. The first build needs network access for the builder image and dependencies.

```sh
python3 scripts/build-linux-package.py debian --component mail --package-release 2
sudo apt install ./target/deb/debian-trixie-mail/gds-mail_0.0.6-2~debian13_amd64.deb
```

The revision must increase for upgrades of the same application version. A new upstream version takes precedence over the package revision. The output directory retains earlier revisions so two packages can be compared. The debug-symbol package is optional. For a prepared Cargo cache, pass `--offline-cargo-cache /path/to/cargo-home`. Only its registry and Git sources are mounted in the builder. Use `--cache-dir /path/to/build-caches` to share compiler outputs between checkouts on the same host. Each target gets its own subdirectory.

For a release offering Google sign-in, add `--google-oauth-client /path/to/google-desktop.json` to the package build command. Use the distributor's Google Desktop app registration approved for the intended audience. The package installs its client ID and registration secret in `/usr/share/gds-mail/google-oauth.json`. Anyone with the package can read the registration. Each mailbox owner grants access in their own browser and their tokens stay in their desktop keyring. Test the installed package by entering a test mailbox address and selecting **Sign in with Google** from **Add account**. [Google desktop OAuth](https://developers.google.com/identity/protocols/oauth2/native-app)

For **Sign in with Microsoft**, register a public desktop application in Microsoft Entra for the account types the release serves. To offer the standard entry to both Outlook.com and Microsoft 365 users, select organizational directories and personal Microsoft accounts. Add the public-client redirect `http://127.0.0.1/oauth2/microsoft/common` using the application manifest. The client chooses a free loopback port at sign-in. Grant the delegated Outlook IMAP and SMTP permissions. Organization administrators can restrict consent or disable SMTP AUTH independently. [Desktop app configuration](https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-configuration) · [Loopback redirect registration](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url#localhost-exceptions) · [Exchange delegated protocol permissions](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth)

Pass `--microsoft-oauth-client /path/to/microsoft-desktop.json` to the mail package build. The file contains one public field, `{"client_id":"<application UUID>"}`. The installer validates the UUID and installs the registration at `/usr/share/gds-mail/microsoft-oauth.json`. Developers can point `GDS_MAIL_MICROSOFT_OAUTH_FILE` at a local registration. Test an installed build from **Accounts → Add account → Sign in with Microsoft** using each supported account type. Verify incoming and outgoing access separately.

## Dependencies and licenses

The Debian toolchain resolves linked shared libraries with `dpkg-shlibdeps`. The package control file also declares tools the application starts at runtime, including Python modules, OpenSSL, GnuPG and printing tools. Use the desktop's Wayland compositor, graphics driver, font set, portal and Secret Service for the interactive features that require them. The test desktop uses Mesa software rendering. [Debian shared library discovery](https://manpages.debian.org/trixie/dpkg-dev/dpkg-shlibdeps.1.en.html)

Inside the installed package, `/usr/share/doc/gds-mail/third-party.json` records the Cargo artifacts reported by the build, including build dependencies. It identifies each crate, version, source, declared license, authors when supplied and relative paths to license texts. Original notices and standard license texts have separate fields. A published crate that contains only an SPDX declaration is listed with the corresponding standard text. Records include the publication commit when Cargo provides it. The application lockfile accompanies the inventory, and Debian supplies system-package notices under `/usr/share/doc/<package>/copyright`. The canonical MIT, BSD-3-Clause and Unicode-3.0 fallback texts come from SPDX data v3.26.0. [SPDX license data](https://github.com/spdx/license-list-data/tree/v3.26.0/text)

## Verified Debian 13 amd64 candidate

These historical Debian 13 amd64 packages included a separate viewer. Their recorded download and installed totals include that component. Measure a package built from the current source to obtain the single-binary figures. Sizes in the client column are stripped and unpacked. The runtime totals include 372 packages on the clean base image, before adding the test desktop.

| Package revision | Source commit | Download (bytes) | Native client (bytes) | Application installed (KiB) | Base plus runtime (KiB) |
| --- | --- | ---: | ---: | ---: | ---: |
| 0.0.6-1~debian13 | `0df3f2638` (local verification snapshot) | 54,128,284 | 96,695,016 | 204,892 | 982,526 |
| 0.0.5-8~debian13 | `ff51e1a0` | 51,604,588 | 87,146,472 | 195,525 | 973,159 |
| 0.0.5-7~debian13 | `83ff9a7b` | 51,616,588 | 87,145,320 | 195,524 | 973,158 |
| 0.0.5-5~debian13 | `723cabd0` | 51,681,080 | 87,097,704 | 195,478 | 973,112 |
| 0.0.5-4~debian13 | `1e766628` | 51,625,140 | 86,870,376 | 195,256 | 972,890 |

The SHA-256 digest for the 0.0.6 candidate is `1aec121e6caa74d95b69e44a206658c25ec2c80edfe395bc91d560b4d0e3b743`. Its inventory covers 957 compiled Cargo packages and 558 distinct license files. All notice and standard-text references resolved, including the 125 packages that use a standard text. Both installed executables resolved their linked libraries in Debian. This candidate was built from a local snapshot of the mail worktree with the distributor OAuth registrations omitted.

The SHA-256 digest for 0.0.5 revision 8 is `c51a2d8ddbb3765aa7ea2f443bd96dd97adb68366ea1b34f643f65df3ff94273`. The digest for revision 7 is `d108cb1bfe9da0124dd2dda62d868ba43f13f30970dbd7291c0062110e8a2517`. The digest is `5cc072329ee6b851e2689c58f9c42648e6f207e167a31b7d13a6e7ae49b4ed15` for revision 5 and `3c53a08fe505cfb3049527e46e16ff58f8ee42d7ec8461d718185916f6418942` for revision 4. Each of these 0.0.5 inventories references 554 distinct license files across 922 compiled Cargo packages. All references resolved in the actual .debs. For 119 packages without notice files in their published source, the inventory identifies the declared license and a standard text. Both installed executables resolved their linked libraries in Debian.

The 0.0.6 candidate passed a clean APT installation and an upgrade from a separate Debian system initially installed with 0.0.5-8. In each system the client received HTML, opened a saved draft by subject, delivered one copy and kept the other draft. After purge and reinstall the retained draft could be edited and saved. A separate installation check verified that its default Blitz reader displayed the two colors from a delivered message in one native window.

Revision 8 passed a clean APT installation and a native desktop upgrade from revision 7. Revision 7 passed fresh installation and upgrades from revisions 5 and 6. Revisions 4 and 5 passed fresh installation and upgrades from their respective preceding revisions. In each scenario, the tested client opened received HTML and sent a saved draft exactly once. After purging and reinstalling the application, the retained draft could be opened, edited and saved.

## Upgrade and data retention

Quit GDS Mail using the application menu, including any instance configured for background delivery, before replacing the application. Back up the profile and export required private keys before a version change. On first open, each application store applies its existing schema migration. Drafts, queued submissions, downloaded mail and local archives are user-owned. Upgrading the system package leaves them in place. Treat rollback to an older application schema as a restore from the matching backup.

Removing or purging `gds-mail` removes the system installation. Reinstalling reuses the same user profile. To remove the user's local copy as well, first remove the account through **Accounts** and remove any separately stored keys the user wants discarded from the desktop keyring. Quit the app, then move the user's `gds-mail` directory under `$XDG_DATA_HOME` (usually `~/.local/share`) to the desktop Trash. That directory contains local-only drafts and archives. Emptying the Trash discards the copy. A profile backup and separately exported private keys can be stored elsewhere.

## Reproduce the installation tests

Supply two genuine packages, with the previous revision first.

```sh
python3 bin/mail/tests/release/run.py previous.deb candidate.deb --artifacts /tmp/mail-install-check
```

The test image installs the current package in a fresh Debian filesystem and records the installed package names, versions and Debian Installed-Size values before adding the private desktop tools. One container tests a clean profile. A second image starts with an APT installation of the previous package. In an isolated container, the test creates two drafts with the old client, upgrades directly to the candidate, opens the target draft by its accessible subject and sends it with Ctrl+Enter. An independent IMAP reader checks the single delivery and original text. The display check looks for pixels that belong to the incoming HTML message. A separate draft exercises purge and reinstall. Both containers use internal loopback mail and run the GUI as an unprivileged user.

Add `--benchmark` to produce raw latency samples, a 100,000-header search report, reader process measurements and drag-selection video. The runtime inventory includes the base operating system and excludes the subsequently added test tools. Installed-Size values describe unpacked package content and do not predict the incremental space required on another desktop.
