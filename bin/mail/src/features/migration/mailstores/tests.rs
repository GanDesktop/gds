use super::*;
use std::{fs, os::unix::fs::symlink};
use tempfile::tempdir;

#[test]
fn preview_without_writes_then_cancel_resume_and_check_content() -> Result<()> {
    let root = tempdir()?;
    let data = tempdir()?;
    for dir in [
        "cur",
        "new",
        "tmp",
        ".Projects.Work/cur",
        ".Projects.Work/new",
    ] {
        fs::create_dir_all(root.path().join(dir))?;
    }
    for (name, body) in [
        ("cur/1", "one"),
        ("cur/2", "two"),
        ("new/3", "one"),
        (".Projects.Work/new/1", "one"),
        ("tmp/ignore", "draft"),
    ] {
        fs::write(
            root.path().join(name),
            format!("Subject: Same\r\nMessage-ID: <shared@test>\r\n\r\n{body}"),
        )?;
    }
    symlink("/never-follow", root.path().join("cur/link"))?;
    let (plan, rows) = prepare(MailKind::Maildir, root.path(), "", &|| true, data.path())?;
    assert!(rows.iter().any(|r| r.state == State::Duplicate));
    assert!(
        rows.iter()
            .any(|r| r.state == State::Unsupported && r.source.ends_with("link"))
    );
    assert!(rows.iter().any(|r| r.target == "Maildir/Projects/Work"));
    let db_path = data.path().join("local-mail.sqlite3");
    assert!(!db_path.exists());
    let first = apply_to(
        &plan,
        &|| {
            !db_path.exists()
                || Archive::inspect(&db_path)
                    .ok()
                    .flatten()
                    .and_then(|db| db.folders().ok())
                    .is_none_or(|f| f.iter().map(|f| f.messages).sum::<i64>() == 0)
        },
        data.path(),
    )?;
    assert!(first.cancelled);
    assert_eq!(first.completed, 1);
    let rest = apply_to(&plan, &|| true, data.path())?;
    assert_eq!(rest.completed, 2);
    assert!(rest.failures.is_empty());
    let archived = Archive::open(&db_path)?;
    let id = archived
        .folders()?
        .into_iter()
        .find(|f| f.name == "Maildir")
        .context("Missing root")?
        .id;
    let (_, rows) = prepare(MailKind::Maildir, root.path(), &id, &|| true, data.path())?;
    assert!(
        rows.iter()
            .any(|r| r.target == "Maildir" && r.state == State::Existing)
    );
    assert_eq!(
        rows.iter().filter(|r| r.state == State::Duplicate).count(),
        4
    );
    Ok(())
}

#[test]
fn rejects_changed_message_and_replaced_target() -> Result<()> {
    let root = tempdir()?;
    let data = tempdir()?;
    fs::create_dir(root.path().join("cur"))?;
    let file = root.path().join("cur/1");
    fs::write(&file, b"Subject: before\n\nbody")?;
    let make = || {
        prepare(
            MailKind::Maildir,
            root.path(),
            "Archive",
            &|| true,
            data.path(),
        )
    };
    let (plan, _) = make()?;
    fs::write(&file, b"Subject: after\n\nnew content")?;
    let report = apply_to(&plan, &|| true, data.path())?;
    assert_eq!(report.completed, 0);
    assert_eq!(report.failures.len(), 1);
    let (plan, _) = make()?;
    let db_path = data.path().join("local-mail.sqlite3");
    let db = rusqlite::Connection::open(&db_path)?;
    db.execute("DELETE FROM folders", [])?;
    Archive::open(&db_path)?.create("Archive")?;
    let report = apply_to(&plan, &|| true, data.path())?;
    assert_eq!(report.completed, 0);
    assert!(
        report
            .failures
            .iter()
            .any(|r| r.1.contains("changed since preview"))
    );
    Ok(())
}

#[test]
fn replaced_maildir_directory_is_not_followed() -> Result<()> {
    let root = tempdir()?;
    let outside = tempdir()?;
    let data = tempdir()?;
    fs::create_dir(root.path().join("new"))?;
    fs::write(root.path().join("new/1"), b"From: User\n\nbody")?;
    let (plan, _) = prepare(
        MailKind::Maildir,
        root.path(),
        "Local",
        &|| true,
        data.path(),
    )?;
    fs::write(outside.path().join("1"), b"From: External\n\nbody")?;
    fs::rename(root.path().join("new"), root.path().join("old"))?;
    symlink(outside.path(), root.path().join("new"))?;
    let report = apply_to(&plan, &|| true, data.path())?;
    assert_eq!(report.completed, 0);
    assert_eq!(report.failures.len(), 1);
    Ok(())
}

#[test]
fn same_name_different_uuid_never_overwrites_existing_profile_or_creates_keyring_reference()
-> Result<()> {
    use crate::entities::accounts::{Endpoint, Security, Settings};
    let dir = tempdir()?;
    let endpoint = Endpoint {
        host: "imap.example.test".into(),
        port: 993,
        security: Security::Tls,
        user: "reader".into(),
    };
    let mut profile = Profile {
        id: Uuid::new_v4(),
        revision: 0,
        enabled: false,
        credential: Uuid::nil(),
        settings: Settings {
            name: "Office".into(),
            from: "reader@example.test".into(),
            imap: endpoint.clone(),
            smtp: Endpoint {
                host: "smtp.example.test".into(),
                port: 465,
                ..endpoint
            },
            sent_mode: None,
            sent_folder: None,
            ews: None,
            jmap: None,
            oauth: None,
            network: Default::default(),
        },
    };
    let mut store = Profiles::open(dir.path())?;
    assert!(store.import_disabled(&profile)?);
    assert!(!store.import_disabled(&profile)?);
    let id = profile.id;
    profile.id = Uuid::new_v4();
    profile.settings.smtp.host = "other.example.test".into();
    assert!(store.import_disabled(&profile).is_err());
    let mut imported = store.get(id)?;
    assert!(!imported.enabled && imported.credential.is_nil());
    imported.enabled = true;
    assert!(store.save(&imported).is_err());
    assert!(store.active()?.is_none());
    store.remove(id, imported.revision)?;
    assert!(store.retired()?.is_empty());
    Ok(())
}
