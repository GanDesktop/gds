//! Built-in GDS Lucide icon theme mapping FreeDesktop Icon Naming Spec names to [`IconName`].

use crate::ui::icon::IconName;

/// Built-in GDS Lucide icon theme resolver mapping FreeDesktop Icon Naming Spec
/// identifiers (places, MIME types, devices, and common desktop applications) to bundled
/// monochrome Lucide [`IconName`] artwork.
#[must_use]
pub fn resolve_lucide_icon<S: AsRef<str>>(candidates: &[S]) -> Option<IconName> {
    for candidate in candidates {
        let raw = candidate.as_ref().trim();
        if raw.is_empty() {
            continue;
        }
        if let Some(icon) = match_lucide_name(raw) {
            return Some(icon);
        }
    }
    None
}

fn match_lucide_name(raw: &str) -> Option<IconName> {
    let lower = raw.to_ascii_lowercase();
    let base = lower.strip_suffix("-symbolic").unwrap_or(&lower);
    match base {
        // Places & XDG user directories
        "user-home" | "folder-home" | "go-home" => Some(IconName::House),
        "user-desktop" | "folder-desktop" => Some(IconName::Monitor),
        "folder-documents" => Some(IconName::FileText),
        "folder-download" | "folder-downloads" => Some(IconName::FolderDown),
        "folder-pictures" | "folder-images" => Some(IconName::Images),
        "folder-music" | "folder-sound" => Some(IconName::Music),
        "folder-videos" => Some(IconName::Video),
        "folder-publicshare" => Some(IconName::Users),
        "folder-templates" => Some(IconName::LayoutTemplate),
        "folder-remote" | "network-workgroup" => Some(IconName::Network),
        "folder-open" => Some(IconName::FolderOpen),
        "folder-recent" | "document-open-recent" => Some(IconName::Clock),
        "folder-favorites" | "starred" | "emblem-favorite" => Some(IconName::Star),
        "folder" | "inode-directory" => Some(IconName::Folder),
        "user-trash" | "user-trash-full" => Some(IconName::Trash),
        "tag" | "mail-label" => Some(IconName::Tag),

        // Storage & devices
        "drive-harddisk-encrypted"
        | "drive-removable-media-encrypted"
        | "changes-prevent"
        | "system-lock-screen" => Some(IconName::Lock),
        "drive-optical" | "media-optical" => Some(IconName::Disc),
        "drive-removable-media-usb" => Some(IconName::Usb),
        "network-server" => Some(IconName::Server),
        "drive-harddisk"
        | "drive-removable-media"
        | "media-removable"
        | "media-flash"
        | "computer" => Some(IconName::HardDrive),

        // Standard MIME types
        "application-x-executable"
        | "application-x-sharedlib"
        | "application-x-shellscript"
        | "text-x-shellscript" => Some(IconName::FileTerminal),
        "text-x-script"
        | "text-x-source"
        | "text-rust"
        | "text-x-rust"
        | "text-x-python"
        | "text-x-csrc"
        | "text-x-chdr"
        | "text-x-c++src"
        | "text-javascript"
        | "application-javascript"
        | "application-json"
        | "application-xml"
        | "text-xml"
        | "text-html"
        | "text-css"
        | "text-x-makefile"
        | "application-x-yaml"
        | "application-toml" => Some(IconName::FileCode),
        "application-pdf"
        | "x-office-document"
        | "x-office-spreadsheet"
        | "x-office-presentation"
        | "application-msword"
        | "application-rtf" => Some(IconName::FileType),
        "text-plain" | "text-markdown" | "text-x-generic" => Some(IconName::FileText),
        "image-x-generic" => Some(IconName::FileImage),
        "audio-x-generic" => Some(IconName::FileMusic),
        "video-x-generic" => Some(IconName::FileVideoCamera),
        "package-x-generic"
        | "application-x-archive"
        | "application-zip"
        | "application-gzip"
        | "application-x-tar"
        | "application-x-compressed-tar"
        | "application-x-7z-compressed"
        | "application-x-xz"
        | "application-zstd" => Some(IconName::FileArchive),
        "media-floppy"
        | "application-x-cd-image"
        | "application-vnd.efi.iso"
        | "application-vnd.efi.img"
        | "application-x-raw-disk-image"
        | "application-x-apple-diskimage"
        | "application-vnd.squashfs" => Some(IconName::Disc),
        "application-x-desktop"
        | "application-x-ms-shortcut"
        | "application-x-mswinurl"
        | "emblem-symbolic-link" => Some(IconName::ExternalLink),
        "font-x-generic" => Some(IconName::Type),
        "application-octet-stream" | "unknown" => Some(IconName::File),

        // Common FreeDesktop application icons (for `.desktop` launchers in Lucide mode)
        "utilities-terminal"
        | "org.gnome.console"
        | "org.gnome.terminal"
        | "konsole"
        | "alacritty"
        | "kitty"
        | "foot"
        | "wezterm"
        | "com.mitchellh.ghostty" => Some(IconName::Terminal),
        "web-browser"
        | "internet-web-browser"
        | "firefox"
        | "chromium"
        | "google-chrome"
        | "brave-browser"
        | "vivaldi"
        | "org.gnome.epiphany" => Some(IconName::Globe),
        "system-file-manager"
        | "org.gnome.nautilus"
        | "org.kde.dolphin"
        | "dolphin"
        | "thunar"
        | "io.github.gandesktop.gdsfiles" => Some(IconName::Files),
        "preferences-system" | "preferences-desktop" | "systemsettings" => Some(IconName::Settings),
        "accessories-text-editor"
        | "text-editor"
        | "org.gnome.texteditor"
        | "org.kde.kate"
        | "kate"
        | "gedit"
        | "code"
        | "visual-studio-code"
        | "nvim"
        | "neovim"
        | "vim"
        | "zed" => Some(IconName::FileCode),
        "multimedia-video-player" | "mpv" | "vlc" | "org.gnome.totem" => Some(IconName::Video),
        "multimedia-audio-player" | "audio-player" | "rhythmbox" | "org.kde.elisa" => {
            Some(IconName::Music)
        }
        "image-viewer"
        | "org.gnome.loupe"
        | "org.gnome.eog"
        | "org.kde.gwenview"
        | "io.github.gandesktop.gdsimages" => Some(IconName::Images),
        "mail-client" | "internet-mail" | "thunderbird" => Some(IconName::MessageSquare),
        "system-help" | "help-browser" => Some(IconName::BookOpen),
        "system-search" => Some(IconName::Search),
        "graphics-editor" | "gimp" | "inkscape" | "krita" | "blender" => Some(IconName::Palette),
        "security-high" | "keepassxc" | "bitwarden" => Some(IconName::ShieldCheck),
        "document-viewer" | "org.gnome.evince" | "org.kde.okular" => Some(IconName::FileType),
        "system-software-install" | "org.gnome.software" | "plasmadiscover" => {
            Some(IconName::Download)
        }

        _ => {
            if base.starts_with("image-") {
                Some(IconName::FileImage)
            } else if base.starts_with("audio-") {
                Some(IconName::FileMusic)
            } else if base.starts_with("video-") {
                Some(IconName::FileVideoCamera)
            } else if base.starts_with("font-") || base.starts_with("application-x-font-") {
                Some(IconName::Type)
            } else if base.starts_with("application-vnd.oasis.opendocument.")
                || base.starts_with("application-vnd.openxmlformats-")
            {
                Some(IconName::FileType)
            } else if base.contains("optical") || base.contains("cdrom") || base.contains("dvd") {
                Some(IconName::Disc)
            } else if base.contains("usb") {
                Some(IconName::Usb)
            } else if base.contains("terminal") {
                Some(IconName::Terminal)
            } else {
                None
            }
        }
    }
}
