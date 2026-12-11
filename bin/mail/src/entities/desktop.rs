use super::mailto::Mailto;
use anyhow::{Context, Result, bail, ensure};
use std::path::PathBuf;
use url::Url;
#[derive(Clone, Debug)]
pub(crate) enum Target {
    Compose(Mailto),
    Document(PathBuf),
    Arrival(uuid::Uuid),
}
#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub targets: Vec<Target>,
    pub token: String,
}

impl Request {
    pub(crate) fn from_uris(uris: &[String], token: String) -> Result<Self> {
        let mut targets = Vec::new();
        for value in uris {
            ensure!(
                !value.chars().any(char::is_control),
                "A desktop URI contains control characters"
            );
            let url = Url::parse(value)?;
            targets.push(match url.scheme() {
                "mailto" => Target::Compose(Mailto::parse(&url)?),
                "file" => {
                    let path = url
                        .to_file_path()
                        .ok()
                        .context("Expected a local file URI")?;
                    ensure!(
                        std::fs::metadata(&path)
                            .with_context(|| path.display().to_string())?
                            .is_file(),
                        "Expected a regular EML file"
                    );
                    Target::Document(path)
                }
                other => bail!("Unsupported mail URI scheme: {other}"),
            });
        }
        Ok(Self { targets, token })
    }
}
pub(crate) fn uris(paths: &[PathBuf]) -> Result<Vec<String>> {
    paths
        .iter()
        .map(|p| {
            if let Some(s) = p.to_str()
                && Url::parse(s).is_ok()
                && !p.is_file()
            {
                return Ok(s.to_owned());
            }
            Ok(Url::from_file_path(std::path::absolute(p)?)
                .map_err(|()| anyhow::anyhow!("Invalid local path"))?
                .to_string())
        })
        .collect()
}
pub(crate) fn initial(uris: &[String]) -> Result<Request> {
    Request::from_uris(
        uris,
        std::env::var("XDG_ACTIVATION_TOKEN")
            .or_else(|_| std::env::var("DESKTOP_STARTUP_ID"))
            .unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    #[test]
    fn represents_file_names_losslessly_and_keeps_each_mailto_argument() {
        let temp = tempfile::tempdir().unwrap();
        let paths = [
            temp.path().join("中文 %?.eml"),
            temp.path()
                .join(OsString::from_vec(b"invalid-\xFF.eml".to_vec())),
        ];
        for p in &paths {
            std::fs::write(p, b"Subject: test\r\n\r\nHello").unwrap();
        }
        let args = [
            paths[0].clone(),
            "mailto:?subject=One".into(),
            Url::from_file_path(&paths[1]).unwrap().as_str().into(),
        ];
        let req = initial(&uris(&args).unwrap()).unwrap();
        assert!(
            matches!(&req.targets[..], [Target::Document(first), Target::Compose(m), Target::Document(last)] if first == &paths[0] && m.subject == "One" && last == &paths[1])
        );
    }

    #[test]
    fn rejects_nonlocal_files_directories_and_other_schemes() {
        for value in [
            "file://elsewhere.invalid/a.eml",
            "file:///tmp",
            "https://example.org/a.eml",
        ] {
            assert!(Request::from_uris(&[value.into()], String::new()).is_err());
        }
    }
}
