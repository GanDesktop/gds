# GDS Documentation

GDS (Gan Desktop Suit) is a suite of native **Linux + Wayland** desktop applications (official releases: **GDS Files**, **GDS Images**, and **GDS Portal**).

## Applications & Installation

- **[Installation, Data & Debug](install.md)** · **[简体中文](i18n/zh-CN/install.md)**

| Component | Role | User Guide |
| --- | --- | --- |
| **GDS Files** | Native local, archive, & SFTP/SMB file manager, recursive search, plugins, and picker | [Features](../bin/files/README.md) · [简体中文](../bin/files/docs/i18n/zh-CN/README.md) |
| **GDS Portal** | `org.freedesktop.impl.portal.FileChooser` backend | [Portal README](../bin/portal/README.md) · [NixOS Portal](apps/files/nixos.md#file-chooser-portal) |
| **GDS Images** | Native image viewer, annotator, and metadata editor | [Features](../bin/images/README.md) · [简体中文](../bin/images/docs/i18n/zh-CN/README.md) |
| **GDS Mail** *(preview)* | Native mail client with in-process HTML reader (source / Debian DEB) | [Mail README](../bin/mail/README.md) · [Debian Release](apps/mail/release.md) |
| **GDS Calendar** *(prototype)* | Native `vdir` / CalDAV Wayland calendar | [GDS Calendar](../bin/calendar/README.md) |
| **GDS Agents** *(unmigrated)* | Native BAS session frontend | [Agents README](../bin/agents/README.md) · [简体中文](../bin/agents/docs/i18n/zh-CN/README.md) |
| **GDS Nixes** *(unmigrated)* | Home Manager flake browser | [Nixes README](../bin/nixes/README.md) |

### Distribution & Plugin Guides

- [Nix, NixOS, Home Manager & NUR](nixos.md) · [Files on NixOS](apps/files/nixos.md)
- [Fedora RPM](apps/files/fedora.md) · [Debian / Ubuntu DEB](apps/files/debian.md) · [Arch / AUR](apps/files/arch.md)
- [Files JS Plugins & Scripts](apps/files/plugins-js.md) · [简体中文](apps/files/i18n/zh-CN/plugins-js.md)
- [Changelog](../CHANGELOG.md)
