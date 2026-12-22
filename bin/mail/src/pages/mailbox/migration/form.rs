use super::*;
use anyhow::Context;
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use gds::{
    app::Gds,
    ui::{
        FormFieldProps, SelectFieldProps, SelectOption,
        field::{InputFieldProps, TextareaFieldProps},
    },
};

const KINDS: [Kind; 4] = [Kind::Maildir, Kind::Thunderbird, Kind::Vcard, Kind::Csv];

impl Migration {
    fn choose(self, mail: Mailbox) {
        if self.stage.get_untracked() != Stage::Form {
            return;
        }
        let dir = directory(self.kind.get_untracked());
        let title = text(if dir {
            "mail-migration-choose-dir"
        } else {
            "mail-migration-choose-file"
        });
        let (id, _) = self.begin(Stage::Choosing);
        let task =
            Gds::current()
                .tasks()
                .scope()
                .spawn_named("Choose migration source", async move {
                    let request = SelectedFiles::open_file()
                        .title(title.as_str())
                        .directory(dir)
                        .multiple(false)
                        .send()
                        .await?;
                    match request.response() {
                        Ok(files) => {
                            let uri = files.uris().first().context("No source was selected")?;
                            let path =
                                url::Url::parse(uri.as_str())?
                                    .to_file_path()
                                    .map_err(|()| {
                                        anyhow::anyhow!("Choose a local file or directory")
                                    })?;
                            Ok(Some(path))
                        }
                        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
                        Err(e) => Err(anyhow::Error::from(e)),
                    }
                });
        mail.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                let result = task.await.map_err(anyhow::Error::from).and_then(|r| r);
                if !self.finish(id) {
                    return;
                }
                self.stage.set(Stage::Form);
                match result {
                    Ok(Some(path)) => {
                        self.path.set(path.to_string_lossy().into_owned());
                        self.picked.set_value(Some(path));
                    }
                    Ok(None) => self.notice.set(text("mail-migration-picker-cancelled")),
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            }));
        });
    }

    fn field(
        self,
        label: &'static str,
        hint: &'static str,
        signal: RwSignal<String, LocalStorage>,
        path: bool,
    ) -> AnyView {
        let value = Binding::controlled(Signal::derive_local(move || signal.get()), move |s| {
            signal.set(s);
            if path {
                if self.stage.get_untracked() == Stage::Choosing {
                    self.cancel();
                }
                self.picked.set_value(None);
            }
        });
        let input = NodeRef::new();
        let label_ref = NodeRef::new();
        AnyView::new(view! {
            FormField(
                label = text(label),
                label_ref = label_ref,
                for_control = input,
                class = "mail-migration-field",
            ) {
                InputField(
                    class = "mail-migration-input",
                    compact = true,
                    label = text(label),
                    labelled_by = label_ref,
                    node_ref = input,
                    value = value,
                    placeholder = text(hint),
                )
            }
        })
    }
    fn source_kind(self) -> AnyView {
        let binding = Binding::controlled(
            Signal::derive_local(move || kind_key(self.kind.get()).to_owned()),
            move |key: String| {
                if let Some(k) = KINDS.into_iter().find(|&k| kind_key(k) == key)
                    && k != self.kind.get_untracked()
                {
                    if self.stage.get_untracked() == Stage::Choosing {
                        self.cancel();
                    }
                    self.kind.set(k);
                    self.path.set(String::new());
                    self.picked.set_value(None);
                    self.notice.set(String::new());
                }
            },
        );
        let label_ref = NodeRef::new();
        let options: Vec<SelectOption> = KINDS
            .into_iter()
            .map(|k| {
                let key = kind_key(k);
                SelectOption::new(key, text(key))
            })
            .collect();
        AnyView::new(view! {
            FormField(
                label = text("mail-migration-kind"),
                label_ref = label_ref,
                class = "mail-migration-field",
            ) {
                SelectField(
                    value = binding,
                    options = options,
                    labelled_by = label_ref,
                    label = text("mail-migration-kind"),
                    class = "mail-migration-input",
                )
            }
        })
    }
    fn csv_fields(self) -> AnyView {
        let input = NodeRef::new();
        let label = NodeRef::new();
        AnyView::new(view! {column(class="mail-migration-body"){
            {self.field("mail-migration-csv-name","mail-migration-name-placeholder",self.name,false)}
            FormField(
                label = text("mail-migration-csv-emails"),
                label_ref = label,
                for_control = input,
                class = "mail-migration-field",
            ) {
                TextareaField(
                    class = "mail-migration-textarea",
                    label = text("mail-migration-csv-emails"),
                    labelled_by = label,
                    node_ref = input,
                    value = self.emails,
                    placeholder = text("mail-migration-email-placeholder"),
                )
            }
            text(class="mail-migration-hint") {{text("mail-migration-csv-help")}}
        }})
    }
    pub(super) fn form(self, mail: Mailbox) -> AnyView {
        let picking = Signal::derive_local(move || self.stage.get() == Stage::Choosing);
        AnyView::new(view! {column(class="mail-migration-body"){
            {self.source_kind()}
            row(class="mail-migration-path"){
                {self.field("mail-migration-path","mail-migration-path-placeholder",self.path,true)}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=picking,on:click=move |_|self.choose(mail)) {{move||text(if directory(self.kind.get()){"mail-migration-choose-dir"}else{"mail-migration-choose-file"})}}
            }
            {move||match self.kind.get(){
                Kind::Maildir|Kind::Thunderbird=>Some(self.field("mail-migration-prefix","mail-migration-prefix-placeholder",self.prefix,false)),
                Kind::Csv=>Some(self.csv_fields()),
                Kind::Vcard=>None,
            }}
            text(class="mail-migration-hint") {{move||text(match self.kind.get(){Kind::Maildir=>"mail-migration-local-target",Kind::Thunderbird=>"mail-migration-profile-target",_=>"mail-migration-contact-target"})}}
            {move||{let s=self.notice.get();(!s.is_empty()).then(|| AnyView::new(view!{text(class="mail-migration-notice") {{s}}}))}}
            DialogFooter {
                Button(size=ButtonSize::Sm,disabled=picking,on:click=move |_|self.preview(mail)) {{text("mail-migration-preview")}}
            }
        }})
    }
}
