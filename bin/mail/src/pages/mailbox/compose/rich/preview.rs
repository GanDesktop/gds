use super::*;
use gds::app::Gds;
use std::collections::HashMap;
use zgui_image::ImageBytes;

impl Controls {
    pub(super) fn show_preview(self) {
        let d = self.draft();
        self.samples.set(HashMap::new());
        self.preview.set(true);
        let Some(store) = d.local.store.get_untracked() else {
            return;
        };
        let id = d.local.active.get_untracked();
        let photos = d
            .form
            .attachments
            .get_untracked()
            .into_iter()
            .filter(|a| a.inline.is_some())
            .collect::<Vec<_>>();
        if photos.is_empty() {
            return;
        }
        let task = Gds::current().tasks().scope().spawn_blocking_named(
            "Load compose preview images",
            move || -> anyhow::Result<_> {
                let mut bytes = Vec::new();
                for a in photos {
                    if let Some(cid) = a.inline {
                        bytes.push((cid, store.snapshot_bytes(id, &a)?));
                    }
                }
                Ok(bytes)
            },
        );
        d.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                let result = task.await.map_err(anyhow::Error::from).and_then(|v| v);
                if self.preview.try_get_untracked() != Some(true)
                    || d.local.active.try_get_untracked() != Some(id)
                {
                    return;
                }
                match result {
                    Ok(items) => self.samples.set(
                        items
                            .into_iter()
                            .map(|(cid, b)| (cid, ImageBytes::new(b)))
                            .collect(),
                    ),
                    Err(e) => self.notice.set(e.to_string()),
                }
            }))
        });
    }
    fn formatted(self) -> AnyView {
        let d = self.draft();
        let body = d.form.body.get();
        let format = d.form.format.get();
        let pics = self.samples.get();
        let mut number = 0;
        let lines = format.lines(&body).into_iter().map(|line| {
            let mut runs = Vec::new();
            if let Some(ordered) = line.list {
                number += 1;
                let label = if ordered { format!("{number}.\u{a0}") } else { "•\u{a0}".into() };
                runs.push(AnyView::new(view! {text {{label}}}));
            } else {
                number = 0;
            }
            if line.runs.is_empty() {
                runs.push(AnyView::new(view!{text {" "}}));
            }
            for run in line.runs {
                if run.image.is_some() && !run.image_start { continue; }
                if let Some(pic) = run.image.and_then(|cid| pics.get(&cid)) {
                    let url = pic.url();
                    let label = run.alt.to_owned();
                    runs.push(AnyView::new(view! {image(class="mail-rich-preview-image",src=Some(url),a11y:label=label)}));
                } else {
                    let t = if run.image.is_some() {run.alt} else {run.text};
                    // A native text node trims edge whitespace when it is a flex item.
                    let leading = t.len() - t.trim_start_matches(' ').len();
                    let rest = &t[leading..];
                    let central = rest.trim_end_matches(' ');
                    let value = format!("{}{}{}", "\u{a0}".repeat(leading), central,
                        "\u{a0}".repeat(rest.len() - central.len()));
                    runs.push(AnyView::new(view! {text(class="mail-rich-run",class:mail-rich-bold=run.bold,
                        class:mail-rich-italic=run.italic,class:mail-rich-link=run.link.is_some()) {{value}}}));
                }
            }
            AnyView::new(view! {row(class="mail-rich-line") {{runs}}})
        }).collect::<Vec<_>>();
        AnyView::new(view! {column(class="mail-rich-sample") {{lines}}})
    }
    pub(super) fn preview_dialog(self) -> AnyView {
        AnyView::new(view! {ModalDialog(open=self.preview,size=DialogSize::Lg){
            column(class="mail-source-panel"){
                DialogTitle {{text("mail-rich-preview")}}
                scroll(class="mail-rich-scroll") {{move||self.formatted()}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.preview.set(false)) {{text("mail-close")}}
            }
        }})
    }
}
