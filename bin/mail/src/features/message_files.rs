//! File portal requests and exact-byte exports of message documents.
mod retention;
mod transfer;
use anyhow::Result;
use ashpd::desktop::{
    ResponseError,
    file_chooser::{FileFilter, SelectedFiles},
};
use std::{path::PathBuf, sync::Arc};
pub(crate) use transfer::{save_stream, viewer_stream};

#[derive(Clone)]
pub(crate) struct Export {
    pub name: String,
    pub bytes: Arc<[u8]>,
}

pub(crate) async fn choose(title: String, name: Option<String>) -> Result<Option<PathBuf>> {
    let response = match name {
        Some(name) => {
            SelectedFiles::save_file()
                .title(&*title)
                .current_name(&*name)
                .send()
                .await?
        }
        None => {
            SelectedFiles::open_file()
                .title(&*title)
                .filter(
                    FileFilter::new("EML")
                        .glob("*.eml")
                        .glob("*.EML")
                        .mimetype("message/rfc822"),
                )
                .send()
                .await?
        }
    };
    match response.response() {
        Ok(files) => files
            .uris()
            .first()
            .map(|uri| {
                url::Url::parse(uri.as_str())?
                    .to_file_path()
                    .map_err(|()| anyhow::anyhow!("Expected a local file"))
            })
            .transpose(),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) enum Saved {
    Written,
    Exists,
}

#[cfg(test)]
mod tests;
