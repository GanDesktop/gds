//! FreeDesktop Icon Theme Specification (0.13) index builder and lookup engine.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{xdg_icon_search_roots, xdg_pixmap_search_roots};

const HICOLOR_THEME: &str = "hicolor";
const MAX_THEME_CHAIN_LEN: usize = 32;
const MAX_SUBDIRS_PER_THEME: usize = 512;
const MAX_INDEX_THEME_BYTES: u64 = 2 * 1024 * 1024;

/// Image format supported by GDS's icon renderer (XPM is intentionally skipped).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconFormat {
    Svg,
    Png,
}

impl IconFormat {
    const fn extension(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Png => "png",
        }
    }

    const fn priority(self) -> u8 {
        match self {
            Self::Svg => 0,
            Self::Png => 1,
        }
    }
}

/// Requested icon presentation style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IconStyle {
    /// Prefer full-color icons, falling back to `*-symbolic` only when no color variant exists.
    #[default]
    Color,
    /// Prefer `*-symbolic` monochrome icons (recolored to `currentColor`), falling back to color.
    Symbolic,
}

/// Resolved icon file on disk with format and symbolic metadata.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResolvedIcon {
    pub path: PathBuf,
    pub format: IconFormat,
    /// `true` when the matched icon stem ends with `-symbolic` (recolorable monochrome artwork).
    pub is_symbolic: bool,
}

/// Summary of an installed icon theme discovered on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconThemeSummary {
    /// Directory identifier used in configuration (e.g. `"breeze-dark"`, `"Adwaita"`).
    pub id: String,
    /// Human-readable `Name=` from `index.theme` (falls back to `id`).
    pub display_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SizeType {
    Fixed,
    Scalable,
    Threshold,
}

#[derive(Clone, Debug)]
struct DirSpec {
    rel_path: String,
    size: u32,
    scale: u32,
    min_size: u32,
    max_size: u32,
    threshold: u32,
    kind: SizeType,
}

impl DirSpec {
    fn matches_size(&self, icon_size: u32, icon_scale: u32) -> bool {
        if self.scale != icon_scale {
            return false;
        }
        match self.kind {
            SizeType::Fixed => self.size == icon_size,
            SizeType::Scalable => self.min_size <= icon_size && icon_size <= self.max_size,
            SizeType::Threshold => {
                self.size.saturating_sub(self.threshold) <= icon_size
                    && icon_size <= self.size.saturating_add(self.threshold)
            }
        }
    }

    /// Exact FreeDesktop Icon Theme Spec 0.13 `DirectorySizeDistance`.
    fn size_distance(&self, icon_size: u32, icon_scale: u32) -> u32 {
        let wanted = icon_size.saturating_mul(icon_scale);
        match self.kind {
            SizeType::Fixed => self.size.saturating_mul(self.scale).abs_diff(wanted),
            SizeType::Scalable => {
                let min_scaled = self.min_size.saturating_mul(self.scale);
                let max_scaled = self.max_size.saturating_mul(self.scale);
                if wanted < min_scaled {
                    min_scaled - wanted
                } else {
                    wanted.saturating_sub(max_scaled)
                }
            }
            SizeType::Threshold => {
                let low = self
                    .size
                    .saturating_sub(self.threshold)
                    .saturating_mul(self.scale);
                let high = self
                    .size
                    .saturating_add(self.threshold)
                    .saturating_mul(self.scale);
                if wanted < low {
                    self.min_size
                        .saturating_mul(self.scale)
                        .saturating_sub(wanted)
                } else if wanted > high {
                    wanted.saturating_sub(self.max_size.saturating_mul(self.scale))
                } else {
                    0
                }
            }
        }
    }
}

#[derive(Debug)]
struct IndexedDir {
    path: PathBuf,
    spec: DirSpec,
    root_rank: u16,
}

#[derive(Clone, Copy, Debug)]
struct DirHit {
    dir_index: u32,
    format: IconFormat,
}

#[derive(Debug)]
struct ThemeLayer {
    dirs: Vec<IndexedDir>,
    icons: HashMap<Box<str>, Vec<DirHit>>,
}

impl ThemeLayer {
    fn lookup(&self, icon_name: &str, size: u32, scale: u32) -> Option<ResolvedIcon> {
        let hits = self.icons.get(icon_name)?;
        let scale = scale.max(1);
        let size = size.max(1);

        let mut best_key: Option<(u8, u32, u8, u16)> = None;
        let mut best_hit: Option<DirHit> = None;

        for &hit in hits {
            let Some(dir) = self.dirs.get(hit.dir_index as usize) else {
                continue;
            };
            let exact_rank = u8::from(!dir.spec.matches_size(size, scale));
            let distance = if exact_rank == 0 {
                0
            } else {
                dir.spec.size_distance(size, scale)
            };
            let key = (exact_rank, distance, hit.format.priority(), dir.root_rank);
            if best_key.is_none_or(|current| key < current) {
                best_key = Some(key);
                best_hit = Some(hit);
            }
        }

        let hit = best_hit?;
        let dir = self.dirs.get(hit.dir_index as usize)?;
        let file_name = format!("{icon_name}.{}", hit.format.extension());
        Some(ResolvedIcon {
            path: dir.path.join(file_name),
            format: hit.format,
            is_symbolic: icon_name.ends_with("-symbolic"),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PathStamp {
    path: PathBuf,
    exists: bool,
    is_dir: bool,
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl PathStamp {
    fn capture(path: &Path) -> Self {
        match fs::metadata(path) {
            Ok(meta) => {
                #[cfg(unix)]
                let (device, inode, ctime, ctime_nsec) = {
                    use std::os::unix::fs::MetadataExt as _;
                    (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
                };
                Self {
                    path: path.to_path_buf(),
                    exists: true,
                    is_dir: meta.is_dir(),
                    len: meta.len(),
                    modified: meta.modified().ok(),
                    #[cfg(unix)]
                    device,
                    #[cfg(unix)]
                    inode,
                    #[cfg(unix)]
                    ctime,
                    #[cfg(unix)]
                    ctime_nsec,
                }
            }
            Err(_) => Self {
                path: path.to_path_buf(),
                exists: false,
                is_dir: false,
                len: 0,
                modified: None,
                #[cfg(unix)]
                device: 0,
                #[cfg(unix)]
                inode: 0,
                #[cfg(unix)]
                ctime: 0,
                #[cfg(unix)]
                ctime_nsec: 0,
            },
        }
    }
}

#[derive(Clone, Debug)]
struct SourceSnapshot {
    icon_roots: Vec<PathBuf>,
    pixmap_roots: Vec<PathBuf>,
    watch_paths: Vec<PathBuf>,
    stamps: Vec<PathStamp>,
}

/// Immutable in-memory index for one active icon theme inheritance chain plus pixmaps fallback.
#[derive(Debug)]
pub struct IconThemeIndex {
    theme_name: String,
    layers: Vec<ThemeLayer>,
    pixmaps: HashMap<Box<str>, (PathBuf, IconFormat)>,
    snapshot: SourceSnapshot,
}

impl IconThemeIndex {
    /// Builds an index for `theme_name` across the standard XDG icon and pixmap directories.
    #[must_use]
    pub fn load(theme_name: &str) -> Self {
        let icon_roots = xdg_icon_search_roots();
        let pixmap_roots = xdg_pixmap_search_roots();
        Self::load_from_roots(theme_name, &icon_roots, &pixmap_roots)
    }

    /// Builds an index for `theme_name` using explicit search roots (ideal for isolated tests).
    #[must_use]
    pub fn load_from_roots(
        theme_name: &str,
        icon_roots: &[PathBuf],
        pixmap_roots: &[PathBuf],
    ) -> Self {
        let effective_name = normalize_theme_name(theme_name);

        let mut layers = Vec::new();
        let mut visited = HashSet::new();
        let mut themes_in_chain = Vec::new();
        let mut checked_subdirs = Vec::new();
        let mut queue = VecDeque::new();
        queue.push_back(effective_name.to_owned());

        while let Some(current) = queue.pop_front() {
            if layers.len() >= MAX_THEME_CHAIN_LEN || !visited.insert(current.clone()) {
                continue;
            }
            themes_in_chain.push(current.clone());
            if let Some((layer, inherits, subdirs)) = index_single_theme(&current, icon_roots) {
                layers.push(layer);
                checked_subdirs.extend(subdirs);
                for parent in inherits {
                    if !visited.contains(&parent) {
                        queue.push_back(parent);
                    }
                }
            }
        }

        if !visited.contains(HICOLOR_THEME) {
            themes_in_chain.push(HICOLOR_THEME.to_owned());
            if let Some((layer, _, subdirs)) = index_single_theme(HICOLOR_THEME, icon_roots) {
                layers.push(layer);
                checked_subdirs.extend(subdirs);
            }
        }

        let pixmaps = index_pixmaps(pixmap_roots);
        let snapshot =
            build_source_snapshot(icon_roots, pixmap_roots, &themes_in_chain, &checked_subdirs);

        Self {
            theme_name: effective_name.to_owned(),
            layers,
            pixmaps,
            snapshot,
        }
    }

    /// Name of the requested root theme for this index.
    #[must_use]
    pub fn theme_name(&self) -> &str {
        &self.theme_name
    }

    /// Returns `true` when no themed or pixmap icons were discovered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.layers.iter().all(|layer| layer.icons.is_empty()) && self.pixmaps.is_empty()
    }

    /// Directories and `index.theme` files whose creation or modification invalidates this index.
    #[must_use]
    pub fn watch_paths(&self) -> Vec<PathBuf> {
        self.snapshot.watch_paths.clone()
    }

    /// Returns whether this index still matches the target theme and on-disk directory/index stamps
    /// across the standard XDG search roots.
    #[must_use]
    pub fn is_current(&self, theme_name: &str) -> bool {
        let icon_roots = xdg_icon_search_roots();
        let pixmap_roots = xdg_pixmap_search_roots();
        self.is_current_for(theme_name, &icon_roots, &pixmap_roots)
    }

    /// Returns whether this index still matches `theme_name` and the on-disk stamps under explicit
    /// `icon_roots` and `pixmap_roots`.
    #[must_use]
    pub fn is_current_for(
        &self,
        theme_name: &str,
        icon_roots: &[PathBuf],
        pixmap_roots: &[PathBuf],
    ) -> bool {
        if self.is_empty() || self.theme_name != normalize_theme_name(theme_name) {
            return false;
        }
        if self.snapshot.icon_roots != icon_roots || self.snapshot.pixmap_roots != pixmap_roots {
            return false;
        }
        self.snapshot
            .stamps
            .iter()
            .all(|recorded| PathStamp::capture(&recorded.path) == *recorded)
    }

    /// Resolves a single icon name (with optional Icon Naming Spec `-` segment fallback).
    #[must_use]
    pub fn resolve(
        &self,
        name: &str,
        size: u32,
        scale: u32,
        style: IconStyle,
    ) -> Option<ResolvedIcon> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.resolve_candidate_with_fallbacks(trimmed, size, scale, style)
    }

    /// Resolves the first matching icon across an ordered list of candidate names.
    ///
    /// Each candidate is searched through the complete theme inheritance chain before moving
    /// to less specific candidates so a specific icon in an inherited theme is never shadowed
    /// by a generic fallback icon in a child theme.
    #[must_use]
    pub fn resolve_first<S: AsRef<str>>(
        &self,
        candidates: &[S],
        size: u32,
        scale: u32,
        style: IconStyle,
    ) -> Option<ResolvedIcon> {
        let mut tried = HashSet::new();
        for candidate in candidates {
            let trimmed = candidate.as_ref().trim();
            if trimmed.is_empty() || !tried.insert(trimmed) {
                continue;
            }
            if let Some(found) = self.lookup_exact_styled(trimmed, size, scale, style) {
                return Some(found);
            }
        }
        // Second pass: Icon Naming Spec dash-truncated generic fallbacks (e.g.
        // `drive-removable-media-usb` -> `drive-removable-media`), without prematurely
        // collapsing to single-segment generic words that might conflict with later candidates.
        for candidate in candidates {
            let trimmed = candidate.as_ref().trim();
            if trimmed.is_empty() {
                continue;
            }
            for fallback in dash_fallbacks(trimmed) {
                if !tried.insert(fallback) {
                    continue;
                }
                if let Some(found) = self.lookup_exact_styled(fallback, size, scale, style) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn resolve_candidate_with_fallbacks(
        &self,
        name: &str,
        size: u32,
        scale: u32,
        style: IconStyle,
    ) -> Option<ResolvedIcon> {
        if let Some(found) = self.lookup_exact_styled(name, size, scale, style) {
            return Some(found);
        }
        for fallback in dash_fallbacks(name) {
            if let Some(found) = self.lookup_exact_styled(fallback, size, scale, style) {
                return Some(found);
            }
        }
        None
    }

    fn lookup_exact_styled(
        &self,
        name: &str,
        size: u32,
        scale: u32,
        style: IconStyle,
    ) -> Option<ResolvedIcon> {
        match style {
            IconStyle::Color => {
                if let Some(found) = self.lookup_exact_name(name, size, scale) {
                    return Some(found);
                }
                if !name.ends_with("-symbolic") {
                    let sym = format!("{name}-symbolic");
                    return self.lookup_exact_name(&sym, size, scale);
                }
                None
            }
            IconStyle::Symbolic => {
                if let Some(stripped) = name.strip_suffix("-symbolic") {
                    self.lookup_exact_name(name, size, scale)
                        .or_else(|| self.lookup_exact_name(stripped, size, scale))
                } else {
                    let sym = format!("{name}-symbolic");
                    self.lookup_exact_name(&sym, size, scale)
                        .or_else(|| self.lookup_exact_name(name, size, scale))
                }
            }
        }
    }

    fn lookup_exact_name(&self, name: &str, size: u32, scale: u32) -> Option<ResolvedIcon> {
        for layer in &self.layers {
            if let Some(found) = layer.lookup(name, size, scale) {
                return Some(found);
            }
        }
        if let Some((path, format)) = self.pixmaps.get(name) {
            return Some(ResolvedIcon {
                path: path.clone(),
                format: *format,
                is_symbolic: name.ends_with("-symbolic"),
            });
        }
        None
    }
}

/// Lists installed non-hidden icon themes discovered across standard XDG search roots.
#[must_use]
pub fn available_themes() -> Vec<IconThemeSummary> {
    let roots = xdg_icon_search_roots();
    available_themes_in_roots(&roots)
}

/// Lists installed non-hidden icon themes discovered across explicit `icon_roots`.
#[must_use]
pub fn available_themes_in_roots(icon_roots: &[PathBuf]) -> Vec<IconThemeSummary> {
    let mut seen = HashSet::new();
    let mut themes = Vec::new();
    for root in icon_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if id.starts_with('.') || seen.contains(&id) {
                continue;
            }
            let index_path = path.join("index.theme");
            let Ok((contents, _)) = crate::persistence::regular_file::read_to_string_bounded(
                &index_path,
                MAX_INDEX_THEME_BYTES,
                crate::persistence::regular_file::SymlinkPolicy::Follow,
            ) else {
                continue;
            };
            seen.insert(id.clone());
            let parsed = parse_index_theme(&contents);
            if parsed.hidden || parsed.dirs.is_empty() {
                continue;
            }
            let display_name = parsed
                .display_name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.clone());
            themes.push(IconThemeSummary { id, display_name });
        }
    }
    themes.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    themes
}

fn dash_fallbacks(name: &str) -> Vec<&str> {
    let base = name.strip_suffix("-symbolic").unwrap_or(name);
    let mut result = Vec::new();
    let mut current = base;
    while let Some((prefix, _)) = current.rsplit_once('-') {
        // Keep multi-segment prefixes (and `folder`) so overly broad words like `application`
        // or `text` don't match arbitrary icons outside MIME conventions.
        if prefix.contains('-') || prefix == "folder" {
            result.push(prefix);
        }
        current = prefix;
    }
    result
}

struct ParsedIndexTheme {
    display_name: Option<String>,
    hidden: bool,
    inherits: Vec<String>,
    dirs: Vec<DirSpec>,
}

fn normalize_theme_name(theme_name: &str) -> &str {
    let requested = theme_name.trim();
    if requested.is_empty() {
        HICOLOR_THEME
    } else {
        requested
    }
}

fn build_source_snapshot(
    icon_roots: &[PathBuf],
    pixmap_roots: &[PathBuf],
    themes_in_chain: &[String],
    checked_subdirs: &[PathBuf],
) -> SourceSnapshot {
    let mut watch_paths = Vec::new();
    let mut watch_seen = HashSet::new();
    let mut stamp_paths = Vec::new();
    let mut stamp_seen = HashSet::new();

    let mut push_watch = |path: PathBuf| {
        if watch_seen.insert(path.clone()) {
            watch_paths.push(path);
        }
    };
    let mut push_stamp = |path: PathBuf| {
        if stamp_seen.insert(path.clone()) {
            stamp_paths.push(path);
        }
    };

    for root in icon_roots {
        push_watch(root.clone());
        push_stamp(root.clone());
        for theme in themes_in_chain {
            let theme_dir = root.join(theme);
            let index_file = theme_dir.join("index.theme");
            push_watch(index_file.clone());
            push_watch(theme_dir.clone());
            push_stamp(theme_dir);
            push_stamp(index_file);
        }
    }
    for subdir in checked_subdirs {
        push_stamp(subdir.clone());
    }
    for root in pixmap_roots {
        push_watch(root.clone());
        push_stamp(root.clone());
    }

    let stamps = stamp_paths
        .into_iter()
        .map(|path| PathStamp::capture(&path))
        .collect();

    SourceSnapshot {
        icon_roots: icon_roots.to_vec(),
        pixmap_roots: pixmap_roots.to_vec(),
        watch_paths,
        stamps,
    }
}

fn index_single_theme(
    theme_name: &str,
    icon_roots: &[PathBuf],
) -> Option<(ThemeLayer, Vec<String>, Vec<PathBuf>)> {
    if theme_name.is_empty()
        || theme_name.contains('/')
        || theme_name.contains('\\')
        || theme_name == "."
        || theme_name == ".."
    {
        return None;
    }

    let mut theme_dirs: Vec<(u16, PathBuf)> = Vec::new();
    let mut metadata: Option<ParsedIndexTheme> = None;

    for (rank, root) in icon_roots.iter().enumerate() {
        let candidate = root.join(theme_name);
        if !candidate.is_dir() {
            continue;
        }
        if metadata.is_none()
            && let Ok((contents, _)) = crate::persistence::regular_file::read_to_string_bounded(
                &candidate.join("index.theme"),
                MAX_INDEX_THEME_BYTES,
                crate::persistence::regular_file::SymlinkPolicy::Follow,
            )
        {
            metadata = Some(parse_index_theme(&contents));
        }
        if let Ok(rank_u16) = u16::try_from(rank) {
            theme_dirs.push((rank_u16, candidate));
        }
    }

    let parsed = metadata?;
    let mut dirs = Vec::new();
    let mut checked_subdirs = Vec::new();
    let mut icons: HashMap<Box<str>, Vec<DirHit>> = HashMap::new();

    for (root_rank, theme_root) in theme_dirs {
        for spec in &parsed.dirs {
            let subdir_path = theme_root.join(&spec.rel_path);
            checked_subdirs.push(subdir_path.clone());
            let Ok(read_dir) = fs::read_dir(&subdir_path) else {
                continue;
            };
            let Ok(dir_index) = u32::try_from(dirs.len()) else {
                break;
            };
            let mut added_any = false;
            for entry in read_dir.flatten() {
                let file_name = entry.file_name();
                let Some(file_str) = file_name.to_str() else {
                    continue;
                };
                if file_str.starts_with('.') {
                    continue;
                }
                let Some((stem, format)) = split_icon_filename(file_str) else {
                    continue;
                };
                if stem.is_empty() {
                    continue;
                }
                added_any = true;
                let hit = DirHit { dir_index, format };
                if let Some(list) = icons.get_mut(stem) {
                    list.push(hit);
                } else {
                    icons.insert(Box::from(stem), vec![hit]);
                }
            }
            if added_any {
                dirs.push(IndexedDir {
                    path: subdir_path,
                    spec: spec.clone(),
                    root_rank,
                });
            }
        }
    }

    Some((ThemeLayer { dirs, icons }, parsed.inherits, checked_subdirs))
}

fn index_pixmaps(pixmap_roots: &[PathBuf]) -> HashMap<Box<str>, (PathBuf, IconFormat)> {
    let mut map: HashMap<Box<str>, (PathBuf, IconFormat)> = HashMap::new();
    for root in pixmap_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(file_str) = file_name.to_str() else {
                continue;
            };
            if file_str.starts_with('.') {
                continue;
            }
            let Some((stem, format)) = split_icon_filename(file_str) else {
                continue;
            };
            if stem.is_empty() {
                continue;
            }
            let path = entry.path();
            match map.get(stem) {
                None => {
                    map.insert(Box::from(stem), (path, format));
                }
                Some((_, existing_format)) if format.priority() < existing_format.priority() => {
                    map.insert(Box::from(stem), (path, format));
                }
                Some(_) => {}
            }
        }
    }
    map
}

fn split_icon_filename(name: &str) -> Option<(&str, IconFormat)> {
    if let Some(stem) = name.strip_suffix(".svg") {
        Some((stem, IconFormat::Svg))
    } else if let Some(stem) = name.strip_suffix(".png") {
        Some((stem, IconFormat::Png))
    } else {
        None
    }
}

/// Forgiving FreeDesktop `index.theme` parser supporting `[Icon Theme]` and directory sections.
fn parse_index_theme(contents: &str) -> ParsedIndexTheme {
    let mut sections: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    let mut current_section: Option<&str> = None;

    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            let section_name = section.trim();
            if !section_name.is_empty() {
                current_section = Some(section_name);
                sections.entry(section_name).or_default();
            }
            continue;
        }
        if let Some(section_name) = current_section
            && let Some((key, value)) = line.split_once('=')
        {
            let key = key.trim();
            let value = value.trim();
            if !key.is_empty() {
                sections
                    .entry(section_name)
                    .or_default()
                    .entry(key)
                    .or_insert(value);
            }
        }
    }

    let Some(header) = sections.get("Icon Theme") else {
        return ParsedIndexTheme {
            display_name: None,
            hidden: true,
            inherits: Vec::new(),
            dirs: Vec::new(),
        };
    };

    let display_name = header.get("Name").map(|name| (*name).to_owned());
    let hidden = header
        .get("Hidden")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"));
    let inherits: Vec<String> = header
        .get("Inherits")
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let mut dir_names = Vec::new();
    let mut seen_dirs = HashSet::new();
    for list_key in ["Directories", "ScaledDirectories"] {
        if let Some(raw) = header.get(list_key) {
            for item in raw.split(',').map(str::trim) {
                if item.is_empty()
                    || item.starts_with('/')
                    || item.contains("..")
                    || !seen_dirs.insert(item)
                {
                    continue;
                }
                dir_names.push(item);
                if dir_names.len() >= MAX_SUBDIRS_PER_THEME {
                    break;
                }
            }
        }
    }

    let mut dirs = Vec::with_capacity(dir_names.len());
    for dir_name in dir_names {
        let Some(props) = sections.get(dir_name) else {
            continue;
        };
        let Some(size) = props
            .get("Size")
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|&size| size > 0)
        else {
            continue;
        };
        let scale = props
            .get("Scale")
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|&scale| scale > 0)
            .unwrap_or(1);
        let min_size = props
            .get("MinSize")
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|&val| val > 0)
            .unwrap_or(size);
        let max_size = props
            .get("MaxSize")
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|&val| val > 0)
            .unwrap_or(size);
        let threshold = props
            .get("Threshold")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(2);
        let kind = match props.get("Type").copied() {
            Some(kind) if kind.eq_ignore_ascii_case("Fixed") => SizeType::Fixed,
            Some(kind) if kind.eq_ignore_ascii_case("Scalable") => SizeType::Scalable,
            _ => SizeType::Threshold,
        };
        dirs.push(DirSpec {
            rel_path: dir_name.to_owned(),
            size,
            scale,
            min_size: min_size.min(max_size),
            max_size: max_size.max(min_size),
            threshold,
            kind,
        });
    }

    ParsedIndexTheme {
        display_name,
        hidden,
        inherits,
        dirs,
    }
}
