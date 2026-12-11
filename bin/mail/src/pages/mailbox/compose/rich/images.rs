use super::*;
use crate::entities::{attachment::Attachment, message::raster};
use anyhow::{Context, Result, ensure};
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use gds::app::Gds;

impl Controls {
    pub(super) fn choose_image(self, replace: Option<Uuid>) {
        let d = self.draft();
        if d.importing.get_untracked().is_some() || d.sending.get_untracked() {
            return;
        }
        let t = self.selection();
        let title = text("mail-rich-image");
        let scope = Gds::current().tasks().owner_scope("Mail inline image");
        let task =
            Gds::current()
                .tasks()
                .scope()
                .spawn_named("Choose inline mail image", async move {
                    let response = SelectedFiles::open_file()
                        .title(title.as_str())
                        .multiple(false)
                        .send()
                        .await?;
                    let selected = match response.response() {
                        Ok(value) => value,
                        Err(ashpd::Error::Response(ResponseError::Cancelled)) => {
                            return Ok::<_, anyhow::Error>(None);
                        }
                        Err(e) => return Err(e.into()),
                    };
                    let uri = selected.uris().first().context("Choose an image")?;
                    let path = url::Url::parse(uri.as_str())?
                        .to_file_path()
                        .map_err(|()| anyhow::anyhow!("Choose a local image"))?;
                    let snapshot = scope
                        .spawn_blocking_named("Read inline image", move || -> Result<Attachment> {
                            let mut a = Attachment::snapshot_limited(
                                &path,
                                raster::MAX_RASTER_BYTES as u64,
                                |_, _| {},
                            )?;
                            let bytes = a.bytes.as_deref().context("No image data")?;
                            let info = raster::inspect(bytes).context(
                                "Choose a readable PNG, JPEG, GIF or WebP within the image limits",
                            )?;
                            ensure!(
                                image::load_from_memory_with_format(bytes, info.format).is_ok(),
                                "Unreadable image data"
                            );
                            a.mime = Some(info.mime.into());
                            a.inline = Some(replace.unwrap_or(a.id));
                            Ok(a)
                        })
                        .await??;
                    Ok(Some(snapshot))
                });
        d.importing.set(Some(t.id));
        d.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                let result = task.await.map_err(anyhow::Error::from).and_then(|v| v);
                if d.importing.try_get_untracked().is_none() {
                    return;
                }
                d.importing.set(None);
                if self.open.try_get_untracked().is_none() {
                    return;
                }
                match result {
                    Ok(Some(a)) if self.valid(&t) => {
                        let Some(id) = a.inline else {
                            return;
                        };
                        if replace.is_some() {
                            let range = d.form.format.with_untracked(|format| {
                                format
                                    .0
                                    .iter()
                                    .find(|span| span.style == Style::Image(id))
                                    .map(|span| span.range.clone())
                            });
                            let Some(range) = range else { return };
                            let label = format!("[{}]", a.name);
                            let len = label.len();
                            d.form.attachments.update(|items| {
                                items.retain(|old| old.inline != Some(id));
                                items.push(a);
                            });
                            self.replace(
                                Selection { range, ..t },
                                Fragment {
                                    body: label,
                                    format: Format(vec![Span {
                                        range: 0..len,
                                        style: Style::Image(id),
                                    }]),
                                },
                            );
                        } else {
                            let label = format!("[{}]", a.name);
                            let len = label.len();
                            d.form.attachments.update(|items| items.push(a));
                            self.replace(
                                t,
                                Fragment {
                                    body: label,
                                    format: Format(vec![Span {
                                        range: 0..len,
                                        style: Style::Image(id),
                                    }]),
                                },
                            );
                        }
                    }
                    Ok(Some(_)) => self.notice.set(text("mail-rich-changed")),
                    Ok(None) => {}
                    Err(e) => self
                        .notice
                        .set(format!("{} · {e:#}", text("mail-rich-image-error"))),
                }
            }))
        });
    }
    fn remove_image(self, id: Uuid) {
        let d = self.draft();
        let mut t = self.selection();
        let range = d.form.format.with_untracked(|f| {
            f.0.iter()
                .find(|s| s.style == Style::Image(id))
                .map(|s| s.range.clone())
        });
        if let Some(r) = range {
            t.range = r;
            self.replace(t, Fragment::default());
        }
    }
    pub(super) fn image_rows(self) -> AnyView {
        AnyView::new(move || {
            let list=self.draft().form.attachments.get().into_iter().filter_map(|a|a.inline.map(|id|(id,a.name))).map(|(id,name)|AnyView::new(view!{
                row(class="mail-rich-actions"){
                    text(class="mail-status") {{name}}
                    {self.button("mail-rich-replace-image",move||self.choose_image(Some(id)))}
                    {self.button("mail-rich-remove-image",move||self.remove_image(id))}
                }
            })).collect::<Vec<_>>();
            (!list.is_empty()).then(|| {
                AnyView::new(view! {scroll(class="mail-rich-image-list"){column {{list}}}})
            })
        })
    }
}
