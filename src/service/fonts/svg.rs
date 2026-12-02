//! SVG font snapshots. File discovery and revalidation run on a rendering worker.
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant, SystemTime},
};

use super::SystemFonts;
use resvg::usvg::{
    self,
    fontdb::{Database, Family, Query, Source},
};

// Rendering a frame can measure many strings. Check the source files at most once per interval.
const RECHECK: Duration = Duration::from_secs(5);
const TEXT_BOUNDS_CACHE_CAPACITY: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TextBoundsKey {
    content: String,
    family: String,
    font_size_bits: u32,
}

pub struct SvgFonts {
    db: Arc<Database>,
    bounds: Mutex<HashMap<TextBoundsKey, [f32; 4]>>,
}

impl SvgFonts {
    /// Borrow the underlying `usvg` font database snapshot.
    pub(crate) fn database(&self) -> Arc<Database> {
        Arc::clone(&self.db)
    }

    /// Measure text against this font snapshot, reusing origin-relative bounds across frames.
    pub fn measure_text(
        &self,
        position: [f32; 2],
        content: &str,
        font_size: f32,
        family: &str,
    ) -> Option<[f32; 4]> {
        if content.trim().is_empty()
            || !position[0].is_finite()
            || !position[1].is_finite()
            || !font_size.is_finite()
        {
            return None;
        }
        let key = TextBoundsKey {
            content: content.to_owned(),
            family: family.to_owned(),
            font_size_bits: font_size.to_bits(),
        };
        let cached = self
            .bounds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .copied();
        let bounds = cached.unwrap_or_else(|| {
            let bounds = self.measure_origin(content, font_size, family);
            let mut cache = self
                .bounds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if cache.len() >= TEXT_BOUNDS_CACHE_CAPACITY {
                cache.clear();
            }
            cache.insert(key, bounds);
            bounds
        });
        Some([
            position[0] + bounds[0],
            position[1] + bounds[1],
            bounds[2],
            bounds[3],
        ])
    }

    fn measure_origin(&self, content: &str, font_size: f32, family: &str) -> [f32; 4] {
        let mut body = String::new();
        crate::service::svg::write_text_svg_elements(
            &mut body,
            [0.0, 0.0],
            content,
            font_size,
            family,
            [0, 0, 0, 255],
        );
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8192\" height=\"8192\">{body}</svg>"
        );
        let options = usvg::Options {
            fontdb: Arc::clone(&self.db),
            ..Default::default()
        };
        if let Ok(tree) = usvg::Tree::from_data(svg.as_bytes(), &options) {
            let bbox = tree.root().bounding_box();
            if !tree.root().children().is_empty() && bbox.width() > 0.5 && bbox.height() > 0.5 {
                return [bbox.left(), bbox.top(), bbox.width(), bbox.height()];
            }
        }
        Self::fallback_text_bounds([0.0, 0.0], content, font_size)
    }

    pub(crate) fn fallback_text_bounds(
        position: [f32; 2],
        content: &str,
        font_size: f32,
    ) -> [f32; 4] {
        let size = font_size.max(8.0);
        let mut line_count = 0usize;
        let mut max_width = 0.0f32;
        for line in content.split('\n') {
            line_count += 1;
            let line_width: f32 = line
                .chars()
                .filter(|&ch| crate::service::svg::is_xml10_char(ch))
                .map(|ch| match ch {
                    'i' | 'l' | '1' | '.' | ',' | ':' | ';' | '!' | '|' | '\'' => 0.32 * size,
                    'W' | 'M' | '@' | '%' => 0.84 * size,
                    ' ' => 0.30 * size,
                    _ if ch.is_ascii() => 0.56 * size,
                    _ => 1.0 * size,
                })
                .sum();
            max_width = max_width.max(line_width);
        }
        let width = max_width.max(size * 0.5);
        let top = position[1] + size * 0.15;
        let height = (line_count.max(1) as f32) * size * 1.25;
        [position[0], top, width, height]
    }
}

#[derive(Default)]
pub(super) struct Cache {
    ready: RwLock<Option<Arc<SvgFonts>>>,
    checked: Mutex<Option<(Instant, Sources)>>,
}

impl SystemFonts {
    /// Load or refresh SVG fonts. Call from a worker that may perform filesystem I/O.
    pub fn svg(&self) -> Arc<SvgFonts> {
        self.svg.snapshot(Instant::now(), || {
            let mut db = Database::new();
            db.load_system_fonts();
            set_fallback(&mut db);
            let sources = Sources::for_db(&db);
            let fonts = SvgFonts {
                db: Arc::new(db),
                bounds: Mutex::default(),
            };
            (fonts, sources)
        })
    }

    /// Read the latest published snapshot without loading fonts or inspecting the filesystem.
    pub fn ready_svg(&self) -> Option<Arc<SvgFonts>> {
        self.svg
            .ready
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Cache {
    fn snapshot(&self, now: Instant, load: impl FnOnce() -> (SvgFonts, Sources)) -> Arc<SvgFonts> {
        let mut checked = self
            .checked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((last, sources)) = checked.as_mut()
            && (now.saturating_duration_since(*last) < RECHECK || sources.unchanged())
            && let Some(fonts) = self
                .ready
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        {
            // Advance only after a stamp check so continuously busy renderers still revalidate.
            if now.saturating_duration_since(*last) >= RECHECK {
                *last = now;
            }
            return fonts;
        }
        let (fonts, sources) = load();
        let fonts = Arc::new(fonts);
        *self
            .ready
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(fonts.clone());
        *checked = Some((now, sources));
        fonts
    }
}

fn set_fallback(db: &mut Database) {
    if db
        .query(&Query {
            families: &[Family::SansSerif],
            ..Default::default()
        })
        .is_some()
    {
        return;
    }
    let fallback = ["Noto Sans", "DejaVu Sans", "Liberation Sans"]
        .iter()
        .find_map(|name| {
            db.query(&Query {
                families: &[Family::Name(name)],
                ..Default::default()
            })
            .map(|_| (*name).to_owned())
        })
        .or_else(|| {
            db.faces()
                .find_map(|face| face.families.first().map(|(name, _)| name.clone()))
        });
    if let Some(name) = fallback {
        db.set_sans_serif_family(name);
    }
}

struct Sources {
    environment: Vec<Option<std::ffi::OsString>>,
    paths: Vec<(PathBuf, Stamp)>,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    target: Option<PathBuf>,
    metadata: Option<(SystemTime, u64)>,
}

impl Stamp {
    fn read(path: &Path) -> Self {
        Self {
            target: fs::read_link(path).ok(),
            metadata: fs::metadata(path)
                .ok()
                .and_then(|m| Some((m.modified().ok()?, m.len()))),
        }
    }
}

impl Sources {
    fn env() -> Vec<Option<std::ffi::OsString>> {
        [
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "FONTCONFIG_FILE",
            "FONTCONFIG_PATH",
            "FONTCONFIG_SYSROOT",
            "WINDIR",
            "LOCALAPPDATA",
        ]
        .iter()
        .map(env::var_os)
        .collect()
    }

    fn for_db(db: &Database) -> Self {
        let mut paths = BTreeSet::new();
        let mut roots = vec![];
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let home = env::var_os("HOME").map(PathBuf::from);
            let config_home = env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| home.as_ref().map(|home| home.join(".config")));
            let mut configs = vec![
                PathBuf::from("/etc/fonts/fonts.conf"),
                PathBuf::from("/etc/fonts/local.conf"),
            ];
            if let Some(dir) = config_home {
                configs.push(dir.join("fontconfig/fonts.conf"));
            }
            if let Some(config) = env::var_os("FONTCONFIG_FILE") {
                configs = vec![config.into()];
            }
            let mut fc = fontconfig_parser::FontConfig::default();
            for path in configs {
                let _ = fc.merge_config(&path);
                paths.insert(path);
            }
            for path in fc.config_files {
                if let Some(dir) = path.parent() {
                    paths.insert(dir.to_owned());
                }
                paths.insert(path);
            }
            for dir in fc.dirs {
                let path = match (dir.path.strip_prefix("~"), home.as_ref()) {
                    (Ok(relative), Some(home)) => home.join(relative),
                    _ => dir.path,
                };
                roots.push(path);
            }
            roots.extend([
                PathBuf::from("/usr/share/fonts"),
                PathBuf::from("/usr/local/share/fonts"),
            ]);
            if let Some(home) = home {
                roots.extend([home.join(".fonts"), home.join(".local/share/fonts")]);
            }
            if let Some(dir) = env::var_os("XDG_DATA_HOME") {
                roots.push(PathBuf::from(dir).join("fonts"));
            }
        }
        #[cfg(target_os = "macos")]
        {
            roots.extend([
                PathBuf::from("/Library/Fonts"),
                PathBuf::from("/System/Library/Fonts"),
            ]);
            if let Some(home) = env::var_os("HOME") {
                roots.push(PathBuf::from(home).join("Library/Fonts"));
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(win) = env::var_os("WINDIR") {
                roots.push(PathBuf::from(win).join("Fonts"));
            }
            if let Some(local) = env::var_os("LOCALAPPDATA") {
                roots.push(PathBuf::from(local).join("Microsoft/Windows/Fonts"));
            }
        }
        let mut visited = HashSet::new();
        while let Some(dir) = roots.pop() {
            paths.insert(dir.clone());
            if let Ok(canonical) = fs::canonicalize(&dir)
                && visited.insert(canonical)
                && let Ok(entries) = fs::read_dir(&dir)
            {
                roots.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        }
        for face in db.faces() {
            if let Source::File(path) | Source::SharedFile(path, _) = &face.source {
                paths.insert(path.clone());
                if let Some(dir) = path.parent() {
                    paths.insert(dir.to_owned());
                }
            }
        }
        Self {
            environment: Self::env(),
            paths: paths
                .into_iter()
                .map(|p| {
                    let stamp = Stamp::read(&p);
                    (p, stamp)
                })
                .collect(),
        }
    }

    fn unchanged(&self) -> bool {
        self.environment == Self::env()
            && self
                .paths
                .iter()
                .all(|(path, stamp)| Stamp::read(path) == *stamp)
    }
}

#[cfg(test)]
mod tests;
