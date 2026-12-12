//! Shared domain types and declarative predicate parsers for GDS Files context-menu extensions.

use std::path::{Path, PathBuf};

#[cfg(not(any(feature = "plugins-js", test)))]
use globset::GlobSet;
#[cfg(any(feature = "plugins-js", test))]
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;

/// Icon descriptor declared on a menu or action entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconSpec {
    /// String shorthand: matches a bundled icon name first, else resolves via the active Icon Theme.
    Auto(String),
    /// Explicitly names a bundled monochrome Lucide icon.
    Builtin(String),
    /// Explicitly names a FreeDesktop Icon Theme entry with an optional bundled fallback.
    Theme {
        name: String,
        fallback: Option<String>,
    },
    /// Explicitly points to an absolute local PNG/SVG/raster file with an optional bundled fallback.
    Path {
        path: PathBuf,
        fallback: Option<String>,
    },
}

/// Where an item or submenu appears inside the context menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    TopLevel,
    #[default]
    Actions,
}

/// Which context-menu surface can trigger an action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetSurface {
    #[default]
    Selection,
    Background,
    Both,
}

/// Selection cardinality rule compiled from shorthand keywords or range constraints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CountRule {
    Any,
    Range { min: usize, max: Option<usize> },
    Exact(Vec<usize>),
}

impl CountRule {
    /// Whether `count` satisfies this selection count constraint.
    #[must_use]
    pub fn matches(&self, count: usize) -> bool {
        match self {
            Self::Any => true,
            Self::Range { min, max } => count >= *min && max.is_none_or(|upper| count <= upper),
            Self::Exact(allowed) => allowed.contains(&count),
        }
    }
}

/// Coarse filesystem entry kind filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKindFilter {
    File,
    Directory,
    Symlink,
    Any,
}

/// Single file/directory capability flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    Readable,
    Writable,
    Executable,
    Owner,
    Local,
}

/// Positive or negated capability requirement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityRule {
    pub capability: Capability,
    pub negated: bool,
}

/// Runtime capabilities sampled in memory for a selected entry or current directory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub readable: bool,
    pub writable: bool,
    pub executable: bool,
    pub owner: bool,
    pub local: bool,
}

impl Capabilities {
    #[must_use]
    pub const fn has(self, capability: Capability) -> bool {
        match capability {
            Capability::Readable => self.readable,
            Capability::Writable => self.writable,
            Capability::Executable => self.executable,
            Capability::Owner => self.owner,
            Capability::Local => self.local,
        }
    }

    #[must_use]
    pub fn matches_all(self, rules: &[CapabilityRule]) -> bool {
        rules.iter().all(|rule| {
            let present = self.has(rule.capability);
            if rule.negated { !present } else { present }
        })
    }
}

/// Tab lifetime behavior after a command running inside the embedded Terminal Dock exits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseOnExit {
    #[default]
    Never,
    OnSuccess,
    Always,
}

/// Positive/negative lowercase string matcher (used for schemes, MIME rules, and extensions).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatternList {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

impl PatternList {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }
}

/// Precompiled positive/negative `GlobSet` matcher (used for basenames and folder paths).
#[derive(Clone, Debug, Default)]
pub struct GlobFilter {
    pub include: Option<GlobSet>,
    pub exclude: Option<GlobSet>,
}

impl GlobFilter {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.include.is_none() && self.exclude.is_none()
    }

    #[must_use]
    pub fn matches_path(&self, path: &Path) -> bool {
        if let Some(ref exclude) = self.exclude
            && exclude.is_match(path)
        {
            return false;
        }
        match self.include {
            Some(ref include) => include.is_match(path),
            None => true,
        }
    }
}

/// Compiled zero-I/O visibility predicate for one action.
#[derive(Clone, Debug)]
pub struct Predicate {
    pub surface: TargetSurface,
    pub selection: CountRule,
    pub schemes: PatternList,
    pub kinds: Vec<EntryKindFilter>,
    pub mime_types: PatternList,
    pub extensions: PatternList,
    pub basenames: GlobFilter,
    pub folders: GlobFilter,
    pub capabilities: Vec<CapabilityRule>,
}

// ---------------------------------------------------------------------------
// Raw declarative predicate & icon deserialization helpers
// ---------------------------------------------------------------------------

#[cfg(feature = "plugins-js")]
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawIcon {
    Shorthand(String),
    Detailed {
        builtin: Option<String>,
        theme: Option<String>,
        path: Option<PathBuf>,
        fallback: Option<String>,
    },
}

#[cfg(feature = "plugins-js")]
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawSelection {
    Keyword(String),
    ExactOne(usize),
    Detailed {
        min: Option<usize>,
        max: Option<usize>,
        exact: Option<Vec<usize>>,
    },
}

#[cfg(feature = "plugins-js")]
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct RawWhen {
    pub surface: TargetSurface,
    pub selection: Option<RawSelection>,
    pub schemes: Option<Vec<String>>,
    pub kinds: Vec<EntryKindFilter>,
    #[serde(alias = "mimeTypes")]
    pub mime_types: Vec<String>,
    pub extensions: Vec<String>,
    pub basenames: Vec<String>,
    #[serde(alias = "caseSensitive")]
    pub case_sensitive: Option<bool>,
    pub folders: Vec<String>,
    pub capabilities: Vec<String>,
    #[serde(alias = "tryExec")]
    pub try_exec: Vec<String>,
}

#[cfg(feature = "plugins-js")]
pub(crate) fn parse_icon(raw: RawIcon) -> Result<IconSpec, String> {
    match raw {
        RawIcon::Shorthand(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err("icon cannot be empty".to_owned());
            }
            let path = Path::new(trimmed);
            if path.is_absolute() {
                Ok(IconSpec::Path {
                    path: path.to_path_buf(),
                    fallback: None,
                })
            } else {
                Ok(IconSpec::Auto(trimmed.to_owned()))
            }
        }
        RawIcon::Detailed {
            builtin,
            theme,
            path,
            fallback,
        } => {
            let builtin = normalize_opt_string(builtin);
            let theme = normalize_opt_string(theme);
            let path = path.filter(|p| !p.as_os_str().is_empty());
            let fallback = normalize_opt_string(fallback);
            let specified = usize::from(builtin.is_some())
                + usize::from(theme.is_some())
                + usize::from(path.is_some());
            if specified != 1 {
                return Err(
                    "icon object must specify exactly one of `builtin`, `theme`, or `path`"
                        .to_owned(),
                );
            }
            if let Some(name) = builtin {
                return Ok(IconSpec::Builtin(name));
            }
            if let Some(name) = theme {
                return Ok(IconSpec::Theme { name, fallback });
            }
            let Some(path) = path else {
                return Err("icon path is missing".to_owned());
            };
            if !path.is_absolute() {
                return Err(format!(
                    "icon path must be absolute, got {}",
                    path.display()
                ));
            }
            Ok(IconSpec::Path { path, fallback })
        }
    }
}

#[cfg(feature = "plugins-js")]
pub(crate) fn parse_selection(
    raw: Option<RawSelection>,
    surface: TargetSurface,
) -> Result<CountRule, String> {
    let Some(raw) = raw else {
        return Ok(match surface {
            TargetSurface::Selection => CountRule::Range { min: 1, max: None },
            TargetSurface::Background | TargetSurface::Both => CountRule::Any,
        });
    };
    match raw {
        RawSelection::Keyword(word) => match word.trim().to_ascii_lowercase().as_str() {
            "single" => Ok(CountRule::Exact(vec![1])),
            "multiple" => Ok(CountRule::Range { min: 2, max: None }),
            "any" => Ok(CountRule::Any),
            "none" => Ok(CountRule::Exact(vec![0])),
            other => Err(format!(
                "unsupported selection keyword `{other}` (expected single, multiple, any, or none)"
            )),
        },
        RawSelection::ExactOne(count) => Ok(CountRule::Exact(vec![count])),
        RawSelection::Detailed { min, max, exact } => {
            if let Some(exact_list) = exact {
                if min.is_some() || max.is_some() {
                    return Err("selection rule cannot combine `exact` with `min`/`max`".to_owned());
                }
                if exact_list.is_empty() {
                    return Err("selection `exact` list cannot be empty".to_owned());
                }
                return Ok(CountRule::Exact(exact_list));
            }
            let lower = min.unwrap_or(0);
            if let Some(upper) = max
                && lower > upper
            {
                return Err(format!("selection `min` ({lower}) exceeds `max` ({upper})"));
            }
            Ok(CountRule::Range { min: lower, max })
        }
    }
}

#[cfg(any(feature = "plugins-js", test))]
pub(crate) fn parse_pattern_list(raw: Vec<String>, strip_leading_dot: bool) -> PatternList {
    let mut list = PatternList::default();
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (negated, rest) = match trimmed.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, trimmed),
        };
        let normalized = if strip_leading_dot {
            rest.strip_prefix('.').unwrap_or(rest)
        } else {
            rest
        }
        .to_ascii_lowercase();
        if normalized.is_empty() {
            continue;
        }
        let target = if negated {
            &mut list.exclude
        } else {
            &mut list.include
        };
        if !target.contains(&normalized) {
            target.push(normalized);
        }
    }
    list
}

#[cfg(any(feature = "plugins-js", test))]
pub(crate) fn compile_glob_filter(
    patterns: &[String],
    case_sensitive: bool,
    literal_separator: bool,
) -> Result<GlobFilter, String> {
    let mut include_builder = GlobSetBuilder::new();
    let mut exclude_builder = GlobSetBuilder::new();
    let mut has_include = false;
    let mut has_exclude = false;

    for raw in patterns {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (negated, pattern) = match trimmed.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, trimmed),
        };
        if pattern.is_empty() {
            continue;
        }
        let glob = GlobBuilder::new(pattern)
            .case_insensitive(!case_sensitive)
            .literal_separator(literal_separator)
            .build()
            .map_err(|err| format!("invalid glob pattern `{pattern}`: {err}"))?;
        if negated {
            exclude_builder.add(glob);
            has_exclude = true;
        } else {
            include_builder.add(glob);
            has_include = true;
        }
    }

    let include = if has_include {
        Some(
            include_builder
                .build()
                .map_err(|err| format!("cannot compile include glob set: {err}"))?,
        )
    } else {
        None
    };
    let exclude = if has_exclude {
        Some(
            exclude_builder
                .build()
                .map_err(|err| format!("cannot compile exclude glob set: {err}"))?,
        )
    } else {
        None
    };
    Ok(GlobFilter { include, exclude })
}

#[cfg(any(feature = "plugins-js", test))]
pub(crate) fn parse_capabilities(raw: &[String]) -> Result<Vec<CapabilityRule>, String> {
    let mut rules = Vec::new();
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (negated, name) = match trimmed.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, trimmed),
        };
        let capability = match name.to_ascii_lowercase().as_str() {
            "readable" => Capability::Readable,
            "writable" => Capability::Writable,
            "executable" => Capability::Executable,
            "owner" => Capability::Owner,
            "local" => Capability::Local,
            other => {
                return Err(format!(
                    "unknown capability `{other}` (expected readable, writable, executable, owner, or local)"
                ));
            }
        };
        rules.push(CapabilityRule {
            capability,
            negated,
        });
    }
    Ok(rules)
}

#[cfg(feature = "plugins-js")]
fn normalize_opt_string(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}
