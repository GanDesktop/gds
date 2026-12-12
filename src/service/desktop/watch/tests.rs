use super::*;
use std::{fs, time::Duration};

async fn changed(receiver: &mut tokio::sync::mpsc::Receiver<()>) {
    tokio::time::timeout(Duration::from_secs(3), receiver.recv())
        .await
        .expect("file change was not observed")
        .expect("live file watcher");
}

async fn drain_until_quiet(receiver: &mut tokio::sync::mpsc::Receiver<()>) {
    while let Ok(event) = tokio::time::timeout(Duration::from_millis(150), receiver.recv()).await {
        event.expect("live file watcher");
    }
}

#[tokio::test]
async fn ignores_unrelated_files_in_watched_directory() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("palette.json");
    fs::write(&target, "initial").unwrap();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut sources = Sources::new(sender);
    sources.set_paths(vec![target.clone()]).unwrap();
    fs::write(&target, "observed").unwrap();
    changed(&mut receiver).await;
    drain_until_quiet(&mut receiver).await;
    fs::write(directory.path().join("unrelated.json"), "ignored").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(150), receiver.recv())
            .await
            .is_err(),
        "unrelated event was forwarded"
    );
}

#[tokio::test]
async fn watches_parent_symlink_replacement_and_new_target_changes() {
    parent_symlink_replacement(true).await;
}

#[tokio::test]
async fn watches_missing_file_after_parent_symlink_replacement() {
    parent_symlink_replacement(false).await;
}

async fn parent_symlink_replacement(file_exists: bool) {
    let directory = tempfile::tempdir().expect("managed directory sources");
    let first = directory.path().join("first");
    let second = directory.path().join("second");
    fs::create_dir(&first).expect("create first target dir");
    fs::create_dir(&second).expect("create second target dir");
    if file_exists {
        for target in [&first, &second] {
            fs::write(target.join("palette.json"), "initial").expect("seed initial palette");
        }
    }
    let managed = directory.path().join("managed");
    std::os::unix::fs::symlink(&first, &managed).expect("link managed dir to first");
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut sources = Sources::new(sender);
    sources
        .set_paths(vec![managed.join("palette.json")])
        .expect("watch managed palette");

    let replacement = directory.path().join("replacement");
    std::os::unix::fs::symlink(&second, &replacement).expect("link replacement dir to second");
    fs::rename(&replacement, &managed).expect("replace managed symlink");
    changed(&mut receiver).await;
    sources
        .refresh()
        .expect("follow replacement parent symlink");
    drain_until_quiet(&mut receiver).await;
    fs::write(second.join("palette.json"), "updated").expect("write updated palette");
    changed(&mut receiver).await;
}

#[tokio::test]
async fn watches_missing_sources_and_atomic_replacements_through_managed_links() {
    let directory = tempfile::tempdir().expect("theme sources");
    let path = directory.path().join("created/palette.json");
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut sources = Sources::new(sender);
    sources
        .set_paths(vec![path.clone()])
        .expect("watch missing source");
    fs::create_dir(path.parent().expect("source parent")).expect("create source directory");
    changed(&mut receiver).await;
    sources.refresh().expect("follow created directory");
    fs::write(&path, "first").expect("create palette");
    changed(&mut receiver).await;

    let managed = directory.path().join("managed.json");
    std::os::unix::fs::symlink(&path, &managed).expect("managed palette");
    sources
        .set_paths(vec![managed])
        .expect("watch link and resolved source");
    while receiver.try_recv().is_ok() {}
    let replacement = path.with_extension("new");
    fs::write(&replacement, "second").expect("new palette");
    fs::rename(replacement, &path).expect("atomic palette replacement");
    changed(&mut receiver).await;
}

#[tokio::test]
async fn watches_replaced_directory_at_same_path() {
    let directory = tempfile::tempdir().expect("watched directory root");
    let current = directory.path().join("current");
    let replacement = directory.path().join("replacement");
    let retired = directory.path().join("retired");
    fs::create_dir(&current).unwrap();
    fs::create_dir(&replacement).unwrap();
    fs::write(current.join("theme.toml"), "first").unwrap();
    fs::write(replacement.join("theme.toml"), "second").unwrap();

    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut sources = Sources::new(sender);
    sources.set_paths(vec![current.join("theme.toml")]).unwrap();

    fs::rename(&current, &retired).unwrap();
    fs::rename(&replacement, &current).unwrap();
    changed(&mut receiver).await;
    sources
        .refresh()
        .expect("rebind watch to replaced directory inode");
    drain_until_quiet(&mut receiver).await;

    fs::write(current.join("theme.toml"), "third").unwrap();
    changed(&mut receiver).await;
}

fn watch_with_denied_directory(
    sources: &mut Sources,
    target: PathBuf,
    denied: &Path,
) -> notify::Result<()> {
    sources.requested = vec![target];
    sources.refresh_with(|watcher, directory| {
        if directory == denied {
            Err(notify::Error::io(
                std::io::ErrorKind::PermissionDenied.into(),
            ))
        } else {
            watcher.watch(directory, RecursiveMode::NonRecursive)
        }
    })
}

#[tokio::test]
async fn skips_inaccessible_higher_ancestors_but_errors_on_inaccessible_leaf_parent() {
    let directory = tempfile::tempdir().unwrap();
    let locked = directory.path().join("locked");
    let sub = locked.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let target = sub.join("palette.json");
    fs::write(&target, "initial").unwrap();

    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut sources = Sources::new(sender);
    watch_with_denied_directory(&mut sources, target.clone(), &locked)
        .expect("inaccessible higher ancestor should be skipped");
    fs::write(&target, "updated").unwrap();
    changed(&mut receiver).await;

    let leaf_target = locked.join("direct.json");
    assert!(
        matches!(watch_with_denied_directory(&mut sources, leaf_target, &locked).unwrap_err().kind, notify::ErrorKind::Io(error) if error.kind() == std::io::ErrorKind::PermissionDenied),
        "inaccessible essential leaf parent must return an error"
    );
}

#[tokio::test]
async fn refresh_reattempts_previously_inaccessible_ancestor_once_accessible() {
    let directory = tempfile::tempdir().unwrap();
    let locked = directory.path().join("locked");
    let sub = locked.join("sub");
    let replacement = locked.join("replacement");
    let retired = locked.join("retired");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&replacement).unwrap();
    let target = sub.join("palette.json");
    fs::write(&target, "initial").unwrap();
    fs::write(replacement.join("palette.json"), "second").unwrap();

    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut sources = Sources::new(sender);
    watch_with_denied_directory(&mut sources, target.clone(), &locked)
        .expect("inaccessible higher ancestor should be skipped");
    assert!(
        !sources.directories.contains_key(&locked),
        "failed ancestor watch must not be recorded as active"
    );

    // The real backend now accepts the ancestor that the first watch attempt denied.
    sources
        .refresh()
        .expect("refresh re-watches now-accessible ancestor");
    assert!(
        sources.directories.contains_key(&locked),
        "accessible ancestor should be tracked after refresh"
    );
    drain_until_quiet(&mut receiver).await;

    fs::rename(&sub, &retired).unwrap();
    fs::rename(&replacement, &sub).unwrap();
    changed(&mut receiver).await;
}

#[tokio::test]
async fn watches_directory_children_and_ignores_unrelated_siblings() {
    let root = tempfile::tempdir().expect("watched root");
    let plugins = root.path().join("plugins");
    fs::create_dir(&plugins).expect("create plugins dir");
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
    let mut sources = Sources::new(sender);
    sources
        .set_directories(vec![plugins.clone()])
        .expect("watch plugins directory");
    drain_until_quiet(&mut receiver).await;

    fs::write(root.path().join("settings.toml"), "ignored").expect("write sibling file");
    assert!(
        tokio::time::timeout(Duration::from_millis(150), receiver.recv())
            .await
            .is_err(),
        "sibling change outside watched directory must be ignored"
    );

    fs::write(plugins.join("hot.js"), "export default { apiVersion: 1 };").expect("add plugin");
    changed(&mut receiver).await;
}

#[tokio::test]
async fn watches_directory_created_after_startup_and_subsequent_children() {
    let root = tempfile::tempdir().expect("watched root");
    let plugins = root.path().join("app/files/plugins");
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
    let mut sources = Sources::new(sender);
    sources
        .set_directories(vec![plugins.clone()])
        .expect("watch missing plugins directory");
    drain_until_quiet(&mut receiver).await;

    fs::create_dir_all(&plugins).expect("create plugins directory tree");
    changed(&mut receiver).await;
    sources
        .refresh()
        .expect("bind newly created plugins directory");
    drain_until_quiet(&mut receiver).await;

    fs::write(plugins.join("late.js"), "export default { apiVersion: 1 };")
        .expect("create late plugin");
    changed(&mut receiver).await;
}
