//! Domain types and validated TOML schema for GDS native context-menu actions.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;

use crate::service::desktop::entry::sanitize_display_text;

/// Supported schema version for `actions/*.toml` files.
pub const SCHEMA_VERSION: u32 = 1;

/// Default upper bound on per-item command launches when multi-selecting with singular tokens.
pub const DEFAULT_MAX_SPAWNS: usize = 16;

/// Hard ceiling on `max_spawns` to prevent accidental fork-bomb configurations.
pub const MAX_ALLOWED_SPAWNS: usize = 64;

/// Localized display text (`"Label"` or `{ default = "Label", "zh-CN" = "标签" }`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum LocalizedText {
    Plain(String),
    Localized(BTreeMap<String, String>),
}

impl LocalizedText {
    /// Resolve the best non-empty sanitized label for `locales` (in Desktop Entry preference order).
    #[must_use]
    pub fn resolve(&self, locales: &[String]) -> Option<String> {
        match self {
            Self::Plain(raw) => {
                let clean = sanitize_display_text(raw);
                (!clean.is_empty()).then_some(clean)
            }
            Self::Localized(map) => {
                let normalized: Vec<(String, String)> = map
                    .iter()
                    .filter_map(|(key, value)| {
                        let clean = sanitize_display_text(value);
                        if clean.is_empty() {
                            return None;
                        }
                        let norm_key = key.trim().replace('-', "_").to_ascii_lowercase();
                        (!norm_key.is_empty()).then_some((norm_key, clean))
                    })
                    .collect();

                for locale in locales {
                    let wanted = locale.trim().replace('-', "_").to_ascii_lowercase();
                    if let Some((_, text)) = normalized.iter().find(|(k, _)| *k == wanted) {
                        return Some(text.clone());
                    }
                }
                for fallback_key in ["default", "en", "en_us"] {
                    if let Some((_, text)) = normalized.iter().find(|(k, _)| k == fallback_key) {
                        return Some(text.clone());
                    }
                }
                normalized.first().map(|(_, text)| text.clone())
            }
        }
    }

    /// Whether this text contains at least one non-empty sanitized translation.
    #[must_use]
    pub fn has_content(&self) -> bool {
        self.resolve(&[]).is_some()
    }
}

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

/// Selection cardinality rule compiled from TOML shorthand or range table.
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

/// How an action command is executed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    #[default]
    Detached,
    ExternalTerminal,
    EmbeddedTerminal,
    Background,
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

/// Notification policy for `ExecutionMode::Background` completions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundNotify {
    #[default]
    Always,
    OnError,
    Never,
}

/// Working directory strategy for launching an action.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CwdPolicy {
    #[default]
    Parent,
    Current,
    Home,
    Explicit(PathBuf),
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

/// One typed placeholder code supported inside `argv` templates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placeholder {
    /// `%f` (singular local path)
    FilePath,
    /// `%F` (plural local paths)
    FilePaths,
    /// `%u` (singular URI)
    Uri,
    /// `%U` (plural URIs)
    Uris,
    /// `%b` (singular basename)
    Basename,
    /// `%B` (plural basenames)
    Basenames,
    /// `%d` (singular parent directory)
    ParentDir,
    /// `%D` (plural parent directories)
    ParentDirs,
    /// `%w` (singular basename without extension)
    Stem,
    /// `%W` (plural basenames without extension)
    Stems,
    /// `%x` (singular extension without leading dot)
    Extension,
    /// `%X` (plural extensions without leading dot)
    Extensions,
    /// `%C` (current directory path)
    CurrentDir,
    /// `%c` (selected item count)
    Count,
}

impl Placeholder {
    #[must_use]
    pub const fn is_plural(self) -> bool {
        matches!(
            self,
            Self::FilePaths
                | Self::Uris
                | Self::Basenames
                | Self::ParentDirs
                | Self::Stems
                | Self::Extensions
        )
    }

    #[must_use]
    pub const fn is_singular_target(self) -> bool {
        matches!(
            self,
            Self::FilePath
                | Self::Uri
                | Self::Basename
                | Self::ParentDir
                | Self::Stem
                | Self::Extension
        )
    }

    #[must_use]
    pub const fn from_code(code: char) -> Option<Self> {
        match code {
            'f' => Some(Self::FilePath),
            'F' => Some(Self::FilePaths),
            'u' => Some(Self::Uri),
            'U' => Some(Self::Uris),
            'b' => Some(Self::Basename),
            'B' => Some(Self::Basenames),
            'd' => Some(Self::ParentDir),
            'D' => Some(Self::ParentDirs),
            'w' => Some(Self::Stem),
            'W' => Some(Self::Stems),
            'x' => Some(Self::Extension),
            'X' => Some(Self::Extensions),
            'C' => Some(Self::CurrentDir),
            'c' => Some(Self::Count),
            _ => None,
        }
    }
}

/// Segment inside an inline-expanded argument token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgPart {
    Literal(String),
    Placeholder(Placeholder),
}

/// Validated argument template for one `argv` slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgTemplate {
    /// Standalone plural placeholder expanding to `N` separate `OsString` arguments.
    Plural(Placeholder),
    /// Sequence of literals and singular/scalar placeholders concatenated into one `OsString`.
    Single(Vec<ArgPart>),
}

/// Command launch representation: explicit TOML `argv` or drop-in executable script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandSpec {
    Argv(Vec<ArgTemplate>),
    Script(PathBuf),
}

/// Execution specification attached to a validated [`ActionSpec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSpec {
    pub command: CommandSpec,
    pub cwd: CwdPolicy,
    pub mode: ExecutionMode,
    pub close_on_exit: CloseOnExit,
    pub notify: BackgroundNotify,
    pub timeout: Option<Duration>,
    pub max_spawns: usize,
    pub env: Vec<(String, String)>,
}

/// Where an action or menu definition originated on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionSource {
    Toml { path: PathBuf, user_owned: bool },
    Script { path: PathBuf, user_owned: bool },
}

/// Validated custom submenu definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSpec {
    pub id: String,
    pub source: ActionSource,
    pub label: LocalizedText,
    pub icon: Option<IconSpec>,
    pub parent: Option<String>,
    pub placement: Placement,
    pub order: i32,
    pub is_script_folder: bool,
}

/// Validated custom context-menu action definition.
#[derive(Clone, Debug)]
pub struct ActionSpec {
    pub id: String,
    pub source: ActionSource,
    pub label: LocalizedText,
    pub tooltip: Option<LocalizedText>,
    pub icon: Option<IconSpec>,
    pub submenu: Option<String>,
    pub placement: Placement,
    pub order: i32,
    pub destructive: bool,
    pub predicate: Predicate,
    pub run: RunSpec,
    pub is_script: bool,
}

// ---------------------------------------------------------------------------
// Raw TOML schema deserialization & validation
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawActionsFile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub menus: Vec<RawMenu>,
    #[serde(default)]
    pub actions: Vec<RawAction>,
}

const fn default_version() -> u32 {
    SCHEMA_VERSION
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum RawIcon {
    Shorthand(String),
    Detailed {
        builtin: Option<String>,
        theme: Option<String>,
        path: Option<PathBuf>,
        fallback: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawMenu {
    pub id: String,
    pub label: LocalizedText,
    pub icon: Option<RawIcon>,
    pub parent: Option<String>,
    #[serde(default)]
    pub placement: Placement,
    #[serde(default)]
    pub order: i32,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum RawSelection {
    Keyword(String),
    ExactOne(usize),
    Detailed {
        min: Option<usize>,
        max: Option<usize>,
        exact: Option<Vec<usize>>,
    },
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct RawWhen {
    pub surface: TargetSurface,
    pub selection: Option<RawSelection>,
    pub schemes: Option<Vec<String>>,
    pub kinds: Vec<EntryKindFilter>,
    pub mime_types: Vec<String>,
    pub extensions: Vec<String>,
    pub basenames: Vec<String>,
    pub case_sensitive: Option<bool>,
    pub folders: Vec<String>,
    pub capabilities: Vec<String>,
    pub try_exec: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawRun {
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub mode: ExecutionMode,
    #[serde(default)]
    pub close_on_exit: CloseOnExit,
    #[serde(default)]
    pub notify: BackgroundNotify,
    pub timeout_secs: Option<u64>,
    pub max_spawns: Option<usize>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawAction {
    pub id: String,
    pub label: LocalizedText,
    pub tooltip: Option<LocalizedText>,
    pub icon: Option<RawIcon>,
    pub submenu: Option<String>,
    #[serde(default)]
    pub placement: Placement,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub destructive: bool,
    #[serde(default)]
    pub when: RawWhen,
    pub run: RawRun,
}

pub(super) fn parse_icon(raw: RawIcon) -> Result<IconSpec, String> {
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
                    "icon table must specify exactly one of `builtin`, `theme`, or `path`"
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

pub(super) fn parse_selection(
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
                    return Err(
                        "selection table cannot combine `exact` with `min`/`max`".to_owned()
                    );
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

pub(super) fn parse_cwd(raw: Option<String>) -> Result<CwdPolicy, String> {
    let Some(raw) = raw else {
        return Ok(CwdPolicy::Parent);
    };
    let trimmed = raw.trim();
    match trimmed {
        "" | "parent" => Ok(CwdPolicy::Parent),
        "current" => Ok(CwdPolicy::Current),
        "home" => Ok(CwdPolicy::Home),
        other => {
            let path = Path::new(other);
            if path.is_absolute() {
                Ok(CwdPolicy::Explicit(path.to_path_buf()))
            } else {
                Err(format!(
                    "invalid cwd `{other}` (expected parent, current, home, or an absolute path)"
                ))
            }
        }
    }
}

pub(super) fn parse_pattern_list(raw: Vec<String>, strip_leading_dot: bool) -> PatternList {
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

pub(super) fn compile_glob_filter(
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

pub(super) fn parse_capabilities(raw: &[String]) -> Result<Vec<CapabilityRule>, String> {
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

pub(super) fn parse_argv_templates(raw_argv: &[String]) -> Result<Vec<ArgTemplate>, String> {
    if raw_argv.is_empty() {
        return Err("`run.argv` must contain at least an executable".to_owned());
    }
    let mut parsed = Vec::with_capacity(raw_argv.len());
    for (idx, token) in raw_argv.iter().enumerate() {
        if idx == 0 && token.trim().is_empty() {
            return Err("`run.argv[0]` executable cannot be empty".to_owned());
        }
        let template = parse_single_arg_template(token, idx == 0)?;
        parsed.push(template);
    }
    Ok(parsed)
}

fn parse_single_arg_template(token: &str, is_program: bool) -> Result<ArgTemplate, String> {
    if token.len() == 2
        && let Some(code) = token.strip_prefix('%').and_then(|s| s.chars().next())
        && let Some(placeholder) = Placeholder::from_code(code)
        && placeholder.is_plural()
    {
        if is_program {
            return Err(format!(
                "plural placeholder `{token}` cannot be used as executable (`argv[0]`)"
            ));
        }
        return Ok(ArgTemplate::Plural(placeholder));
    }

    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut chars = token.chars();

    while let Some(ch) = chars.next() {
        if ch != '%' {
            literal.push(ch);
            continue;
        }
        let Some(next) = chars.next() else {
            return Err(format!(
                "dangling `%` at end of argument `{token}` (use `%%` for a literal `%`)"
            ));
        };
        if next == '%' {
            literal.push('%');
            continue;
        }
        let Some(placeholder) = Placeholder::from_code(next) else {
            return Err(format!(
                "unknown placeholder `%{next}` in argument `{token}` (use `%%` for a literal `%`)"
            ));
        };
        if placeholder.is_plural() {
            return Err(format!(
                "plural placeholder `%{next}` must be a standalone argv element, not embedded in `{token}`"
            ));
        }
        if !literal.is_empty() {
            parts.push(ArgPart::Literal(std::mem::take(&mut literal)));
        }
        parts.push(ArgPart::Placeholder(placeholder));
    }

    if !literal.is_empty() || parts.is_empty() {
        parts.push(ArgPart::Literal(literal));
    }
    Ok(ArgTemplate::Single(parts))
}

fn normalize_opt_string(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}
