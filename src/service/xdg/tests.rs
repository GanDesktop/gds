use super::*;

#[cfg(unix)]
#[test]
fn resolve_data_and_config_dirs_ignore_relative_paths_and_deduplicate() {
    let default_data = Path::new("/home/alice/.local/share");
    let default_config = Path::new("/home/alice/.config");

    assert_eq!(
        resolve_data_dirs_with_origin(
            Some(OsStr::new("relative/data")),
            Some(OsStr::new("rel/one:./rel/two:")),
            Some(default_data),
        ),
        vec![
            (PathBuf::from("/home/alice/.local/share"), true),
            (PathBuf::from("/usr/local/share"), false),
            (PathBuf::from("/usr/share"), false),
        ]
    );

    assert_eq!(
        resolve_data_dirs_with_origin(
            Some(OsStr::new("/custom/data")),
            Some(OsStr::new("relative:/opt/share:/custom/data:/usr/share")),
            Some(default_data),
        ),
        vec![
            (PathBuf::from("/custom/data"), true),
            (PathBuf::from("/opt/share"), false),
            (PathBuf::from("/usr/share"), false),
        ]
    );

    assert_eq!(
        resolve_config_dirs(
            Some(OsStr::new("")),
            Some(OsStr::new("rel:/etc/custom")),
            Some(default_config),
        ),
        vec![
            PathBuf::from("/home/alice/.config"),
            PathBuf::from("/etc/custom"),
        ]
    );

    assert_eq!(
        resolve_config_dirs(None, None, None),
        vec![PathBuf::from("/etc/xdg")]
    );
}
