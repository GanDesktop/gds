//! Lossless `OsString` placeholder expansion and environment construction for context actions.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use super::{
    matcher::{SelectionContext, TargetItem},
    model::{ActionSpec, ArgPart, ArgTemplate, CommandSpec, CwdPolicy, Placeholder, TargetSurface},
};

/// Errors produced while expanding an action's arguments, working directory, or environment.
#[derive(Debug, thiserror::Error)]
pub enum ExpandError {
    #[error("action `{action}` requires a local filesystem path for `{placeholder}`")]
    MissingLocalPath {
        action: String,
        placeholder: &'static str,
    },
    #[error("action `{action}` requires a local working directory")]
    MissingWorkingDirectory { action: String },
    #[error("action `{action}` expanded to an empty executable")]
    EmptyExecutable { action: String },
    #[error(
        "action `{action}` would launch {count} separate processes (limit is {limit}); narrow the selection or use a plural placeholder like %F"
    )]
    TooManySpawns {
        action: String,
        count: usize,
        limit: usize,
    },
}

/// One fully expanded executable invocation ready for `execve`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandedCommand {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

impl ExpandedCommand {
    /// Combined `[program, args...]` argv vector suitable for [`Desktop::spawn_command`].
    #[must_use]
    pub fn full_argv(&self) -> Vec<OsString> {
        let mut argv = Vec::with_capacity(self.args.len() + 1);
        argv.push(self.program.clone());
        argv.extend(self.args.iter().cloned());
        argv
    }
}

/// One or more expanded commands produced from a single action activation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandedBatch {
    pub commands: Vec<ExpandedCommand>,
}

/// Expand `action` against `ctx` into one or more lossless `OsString` commands.
///
/// # Errors
/// Returns [`ExpandError`] if required local paths or working directories are unavailable, if
/// the executable resolves to an empty string, or if a singular-placeholder multi-selection
/// exceeds `action.run.max_spawns`.
pub fn expand_action(
    action: &ActionSpec,
    ctx: &SelectionContext<'_>,
    home: Option<&Path>,
) -> Result<ExpandedBatch, ExpandError> {
    let base_env = build_env(action, ctx);

    match &action.run.command {
        CommandSpec::Script(script_path) => {
            let cwd = resolve_cwd(
                &action.id,
                &action.run.cwd,
                ctx.items.first().and_then(|item| item.parent_dir),
                ctx.current_dir,
                home,
            )?;
            let args = match ctx.surface {
                TargetSurface::Background => vec![
                    ctx.current_dir
                        .map(|p| p.as_os_str().to_owned())
                        .ok_or_else(|| ExpandError::MissingWorkingDirectory {
                            action: action.id.clone(),
                        })?,
                ],
                TargetSurface::Selection | TargetSurface::Both => {
                    let mut out = Vec::with_capacity(ctx.items.len());
                    for item in ctx.items {
                        let path = item.path.ok_or_else(|| ExpandError::MissingLocalPath {
                            action: action.id.clone(),
                            placeholder: "script argument",
                        })?;
                        out.push(path.as_os_str().to_owned());
                    }
                    out
                }
            };
            Ok(ExpandedBatch {
                commands: vec![ExpandedCommand {
                    program: script_path.as_os_str().to_owned(),
                    args,
                    cwd,
                    env: base_env,
                }],
            })
        }
        CommandSpec::Argv(templates) => {
            let has_plural = templates
                .iter()
                .any(|tpl| matches!(tpl, ArgTemplate::Plural(_)));
            let has_singular = templates.iter().any(|tpl| match tpl {
                ArgTemplate::Plural(_) => false,
                ArgTemplate::Single(parts) => parts.iter().any(
                    |part| matches!(part, ArgPart::Placeholder(code) if code.is_singular_target()),
                ),
            });

            if ctx.items.len() > 1 && has_singular && !has_plural {
                if ctx.items.len() > action.run.max_spawns {
                    return Err(ExpandError::TooManySpawns {
                        action: action.id.clone(),
                        count: ctx.items.len(),
                        limit: action.run.max_spawns,
                    });
                }
                let mut commands = Vec::with_capacity(ctx.items.len());
                for item in ctx.items {
                    let single_slice = std::slice::from_ref(item);
                    let cwd = resolve_cwd(
                        &action.id,
                        &action.run.cwd,
                        item.parent_dir,
                        ctx.current_dir,
                        home,
                    )?;
                    let (program, args) =
                        expand_argv_for_slice(&action.id, templates, single_slice, ctx)?;
                    commands.push(ExpandedCommand {
                        program,
                        args,
                        cwd,
                        env: base_env.clone(),
                    });
                }
                Ok(ExpandedBatch { commands })
            } else {
                let cwd = resolve_cwd(
                    &action.id,
                    &action.run.cwd,
                    ctx.items.first().and_then(|item| item.parent_dir),
                    ctx.current_dir,
                    home,
                )?;
                let (program, args) = expand_argv_for_slice(&action.id, templates, ctx.items, ctx)?;
                Ok(ExpandedBatch {
                    commands: vec![ExpandedCommand {
                        program,
                        args,
                        cwd,
                        env: base_env,
                    }],
                })
            }
        }
    }
}

fn expand_argv_for_slice(
    action_id: &str,
    templates: &[ArgTemplate],
    items: &[TargetItem<'_>],
    ctx: &SelectionContext<'_>,
) -> Result<(OsString, Vec<OsString>), ExpandError> {
    let mut expanded = Vec::with_capacity(templates.len());
    for template in templates {
        match template {
            ArgTemplate::Plural(placeholder) => {
                expand_plural_placeholder(action_id, *placeholder, items, ctx, &mut expanded)?;
            }
            ArgTemplate::Single(parts) => {
                let mut token = OsString::new();
                for part in parts {
                    match part {
                        ArgPart::Literal(lit) => token.push(lit),
                        ArgPart::Placeholder(code) => {
                            let value = expand_single_placeholder(action_id, *code, items, ctx)?;
                            token.push(value);
                        }
                    }
                }
                expanded.push(token);
            }
        }
    }

    let mut iter = expanded.into_iter();
    let Some(program) = iter.next().filter(|p| !p.is_empty()) else {
        return Err(ExpandError::EmptyExecutable {
            action: action_id.to_owned(),
        });
    };
    Ok((program, iter.collect()))
}

fn expand_plural_placeholder(
    action_id: &str,
    placeholder: Placeholder,
    items: &[TargetItem<'_>],
    ctx: &SelectionContext<'_>,
    out: &mut Vec<OsString>,
) -> Result<(), ExpandError> {
    if items.is_empty() {
        // On directory background clicks, allow %F/%D/%U to expand to the current directory if present.
        match placeholder {
            Placeholder::FilePaths | Placeholder::ParentDirs => {
                if let Some(dir) = ctx.current_dir {
                    out.push(dir.as_os_str().to_owned());
                }
            }
            Placeholder::Uris => {
                if let Some(uri) = ctx.current_dir_uri {
                    out.push(OsString::from(uri));
                }
            }
            _ => {}
        }
        return Ok(());
    }

    for item in items {
        let val = match placeholder {
            Placeholder::FilePaths => {
                item.path.map(|p| p.as_os_str().to_owned()).ok_or_else(|| {
                    ExpandError::MissingLocalPath {
                        action: action_id.to_owned(),
                        placeholder: "%F",
                    }
                })?
            }
            Placeholder::Uris => OsString::from(item.uri),
            Placeholder::Basenames => item.file_name.to_owned(),
            Placeholder::ParentDirs => item
                .parent_dir
                .or(ctx.current_dir)
                .map(|p| p.as_os_str().to_owned())
                .ok_or_else(|| ExpandError::MissingLocalPath {
                    action: action_id.to_owned(),
                    placeholder: "%D",
                })?,
            Placeholder::Stems => file_stem_os(item.file_name),
            Placeholder::Extensions => file_ext_os(item.file_name),
            _ => unreachable!("non-plural placeholder passed to expand_plural_placeholder"),
        };
        out.push(val);
    }
    Ok(())
}

fn expand_single_placeholder(
    action_id: &str,
    placeholder: Placeholder,
    items: &[TargetItem<'_>],
    ctx: &SelectionContext<'_>,
) -> Result<OsString, ExpandError> {
    match placeholder {
        Placeholder::CurrentDir => ctx
            .current_dir
            .or_else(|| items.first().and_then(|item| item.parent_dir))
            .map(|p| p.as_os_str().to_owned())
            .ok_or_else(|| ExpandError::MissingLocalPath {
                action: action_id.to_owned(),
                placeholder: "%C",
            }),
        Placeholder::Count => Ok(OsString::from(ctx.items.len().to_string())),
        Placeholder::FilePath => items
            .first()
            .and_then(|item| item.path)
            .or(ctx.current_dir)
            .map(|p| p.as_os_str().to_owned())
            .ok_or_else(|| ExpandError::MissingLocalPath {
                action: action_id.to_owned(),
                placeholder: "%f",
            }),
        Placeholder::Uri => items
            .first()
            .map(|item| OsString::from(item.uri))
            .or_else(|| ctx.current_dir_uri.map(OsString::from))
            .ok_or_else(|| ExpandError::MissingLocalPath {
                action: action_id.to_owned(),
                placeholder: "%u",
            }),
        Placeholder::Basename => Ok(items
            .first()
            .map(|item| item.file_name.to_owned())
            .or_else(|| {
                ctx.current_dir
                    .and_then(Path::file_name)
                    .map(OsStr::to_owned)
            })
            .unwrap_or_default()),
        Placeholder::ParentDir => items
            .first()
            .and_then(|item| item.parent_dir)
            .or(ctx.current_dir)
            .map(|p| p.as_os_str().to_owned())
            .ok_or_else(|| ExpandError::MissingLocalPath {
                action: action_id.to_owned(),
                placeholder: "%d",
            }),
        Placeholder::Stem => Ok(items
            .first()
            .map(|item| file_stem_os(item.file_name))
            .or_else(|| ctx.current_dir.and_then(Path::file_name).map(file_stem_os))
            .unwrap_or_default()),
        Placeholder::Extension => Ok(items
            .first()
            .map(|item| file_ext_os(item.file_name))
            .unwrap_or_default()),
        _ => unreachable!("plural placeholder inside ArgTemplate::Single"),
    }
}

fn file_stem_os(file_name: &OsStr) -> OsString {
    Path::new(file_name)
        .file_stem()
        .map_or_else(|| file_name.to_owned(), OsStr::to_owned)
}

fn file_ext_os(file_name: &OsStr) -> OsString {
    Path::new(file_name)
        .extension()
        .map(OsStr::to_owned)
        .unwrap_or_default()
}

fn resolve_cwd(
    action_id: &str,
    policy: &CwdPolicy,
    item_parent: Option<&Path>,
    current_dir: Option<&Path>,
    home: Option<&Path>,
) -> Result<PathBuf, ExpandError> {
    let candidate = match policy {
        CwdPolicy::Parent => item_parent.or(current_dir).or(home),
        CwdPolicy::Current => current_dir.or(item_parent).or(home),
        CwdPolicy::Home => home.or(current_dir).or(item_parent),
        CwdPolicy::Explicit(path) => Some(path.as_path()),
    };
    candidate
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .ok_or_else(|| ExpandError::MissingWorkingDirectory {
            action: action_id.to_owned(),
        })
}

fn build_env(action: &ActionSpec, ctx: &SelectionContext<'_>) -> Vec<(OsString, OsString)> {
    let mut env = Vec::with_capacity(5 + action.run.env.len());
    let surface_str = match ctx.surface {
        TargetSurface::Background => "background",
        TargetSurface::Selection | TargetSurface::Both => "selection",
    };
    env.push((
        OsString::from("GDS_FILES_SURFACE"),
        OsString::from(surface_str),
    ));
    if let Some(dir) = ctx.current_dir {
        env.push((
            OsString::from("GDS_FILES_CURRENT_DIR"),
            dir.as_os_str().to_owned(),
        ));
    }
    env.push((
        OsString::from("GDS_FILES_SELECTED_COUNT"),
        OsString::from(ctx.items.len().to_string()),
    ));

    let mut joined_paths = OsString::new();
    for item in ctx.items {
        if let Some(path) = item.path {
            if !joined_paths.is_empty() {
                joined_paths.push("\n");
            }
            joined_paths.push(path.as_os_str());
        }
    }
    env.push((OsString::from("GDS_FILES_SELECTED_PATHS"), joined_paths));

    let joined_uris = ctx
        .items
        .iter()
        .map(|item| item.uri)
        .collect::<Vec<_>>()
        .join("\n");
    env.push((
        OsString::from("GDS_FILES_SELECTED_URIS"),
        OsString::from(joined_uris),
    ));

    for (key, value) in &action.run.env {
        env.push((OsString::from(key), OsString::from(value)));
    }
    env
}
