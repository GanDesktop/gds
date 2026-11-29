use super::{Export, Saved};
use crate::shared::transfer::Control;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

impl Export {
    fn write(&self, path: &Path, overwrite: bool) -> anyhow::Result<Saved> {
        let transfer = Control::new();
        super::save_stream(path, overwrite, &transfer, |file| {
            self.stream(file, &transfer)
        })
    }

    fn viewer_copy(&self, cache: &Path) -> anyhow::Result<PathBuf> {
        let transfer = Control::new();
        super::transfer::viewer_copy(cache, &self.name, &transfer, |file| {
            self.stream(file, &transfer)
        })
    }
}

#[test]
fn export_is_exact_and_requires_confirmation_before_replacement() {
    let dir = tempfile::tempdir().expect("isolated files");
    let path = dir.path().join("unchanged.eml");
    let first = Export {
        name: "unchanged.eml".into(),
        bytes: Arc::from(&b"Subject: first\r\n\r\n\xff\x00"[..]),
    };
    let second = Export {
        name: first.name.clone(),
        bytes: Arc::from(&b"Subject: next\n\n\x00\x01"[..]),
    };
    assert!(matches!(
        first.write(&path, false).expect("new file"),
        Saved::Written
    ));
    assert!(matches!(
        second.write(&path, false).expect("existing"),
        Saved::Exists
    ));
    assert_eq!(fs::read(&path).expect("initial content"), &*first.bytes);
    assert!(matches!(
        second.write(&path, true).expect("confirmed"),
        Saved::Written
    ));
    assert_eq!(fs::read(&path).expect("replaced"), &*second.bytes);
}

#[test]
fn a_viewer_reuses_exact_copies_and_preserves_an_edit() {
    let cache = tempfile::tempdir().expect("preview cache");
    let part = Export {
        name: "part.pdf".into(),
        bytes: Arc::from(&b"original"[..]),
    };
    let original = part.viewer_copy(cache.path()).expect("initial open");
    assert_eq!(part.viewer_copy(cache.path()).expect("reopen"), original);
    fs::write(&original, b"annotation").expect("external editor");
    let reopened = part
        .viewer_copy(cache.path())
        .expect("pristine second copy");
    assert_ne!(reopened, original);
    assert_eq!(fs::read(original).expect("edited file"), b"annotation");
    assert_eq!(fs::read(reopened).expect("new file"), &*part.bytes);
}

#[test]
fn old_viewer_copies_are_retired_without_deleting_user_edits() {
    use std::time::{Duration, SystemTime};
    let cache = tempfile::tempdir().expect("cache");
    let file = Export {
        name: "原件.pdf".into(),
        bytes: Arc::from(vec![0x32; crate::entities::message::mime::MAX_DOCUMENT + 1]),
    };
    let first = file.viewer_copy(cache.path()).expect("first copy");
    fs::write(&first, b"edit").expect("annotation");
    let next = file.viewer_copy(cache.path()).expect("pristine copy");
    super::retention::sweep(
        &cache.path().join("gds-mail/attachments"),
        SystemTime::now() + Duration::from_secs(8 * 86400),
    );
    assert!(first.is_file());
    assert!(!next.exists());
}

#[test]
fn an_interrupted_transfer_preserves_the_original_and_removes_its_staging_file()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    for replace in [false, true] {
        let path = dir.path().join("同名附件.pdf");
        if replace {
            fs::write(&path, b"old contents")?;
        }
        let control = Control::new();
        let result = super::save_stream(&path, replace, &control, |output| {
            use std::io::Write;
            output.write_all(b"partial bytes")?;
            control.cancel();
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), usize::from(replace));
        if replace {
            assert_eq!(fs::read(&path)?, b"old contents");
        }
    }
    Ok(())
}
