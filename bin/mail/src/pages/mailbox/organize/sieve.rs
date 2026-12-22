use super::{Dialog, Mailbox, Organize, dialogs::paged, text};
use crate::{
    entities::accounts::Security,
    features::transport::{
        Account,
        sieve::{self, Listing, Selection, Site},
    },
};
use anyhow::Result;
use gds::ui::{
    FormFieldOrientation, FormFieldProps,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::DialogTitleProps,
    field::{InputFieldProps, TextareaFieldProps},
    spinner::SpinnerProps,
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[derive(Clone)]
pub(super) struct Editor {
    site: Site,
    listing: Listing,
    original: Option<(String, String)>,
    label: String,
    source: String,
}
#[derive(Clone)]
pub(super) enum Panel {
    Loading(uuid::Uuid),
    Error,
    Endpoint(Site),
    List(Site, Listing),
    Editor(Box<Editor>),
}
fn button(key: &'static str, action: impl Fn() + 'static) -> AnyView {
    AnyView::new(
        view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|action()){{text(key)}}},
    )
}
fn field(key: &'static str, value: RwSignal<String, LocalStorage>) -> AnyView {
    let label = text(key);
    let input = NodeRef::new();
    let label_ref = NodeRef::new();
    AnyView::new(view! {
        FormField(
            label = label.clone(),
            orientation = FormFieldOrientation::Horizontal,
            label_ref = label_ref,
            for_control = input,
            class = "mail-rule-field",
        ) {
            InputField(node_ref = input, labelled_by = label_ref, label = label, value = value)
        }
    })
}
impl Organize {
    fn sieve_task(
        self,
        mail: Mailbox,
        fallback: Panel,
        work: impl FnOnce(Account) -> Result<Panel> + Send + 'static,
        notice: Option<&'static str>,
    ) {
        let id = uuid::Uuid::new_v4();
        self.show(Dialog::Sieve(Panel::Loading(id)));
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Server mail rules",
            move || work(account),
            move |result| {
                if !self.dialog.with_untracked(
                    |d| matches!(d,Some(Dialog::Sieve(Panel::Loading(t))) if *t==id),
                ) {
                    return;
                }
                match result {
                    Ok(panel) => {
                        let warning = match &panel {
                            Panel::Editor(e) => e.listing.warning.clone(),
                            Panel::List(_, l) => l.warning.clone(),
                            _ => None,
                        };
                        self.show(Dialog::Sieve(panel));
                        if let Some(key) = notice {
                            let mut message = text(key);
                            if let Some(warning) = warning {
                                message.push(' ');
                                message.push_str(&warning);
                            }
                            self.notice.set(message.clone());
                            mail.status.set(message);
                        }
                    }
                    Err(e) => {
                        self.show(Dialog::Sieve(fallback));
                        self.error(mail, e);
                    }
                }
            },
        );
    }
    pub(super) fn open_sieve(self, mail: Mailbox) {
        self.sieve_task(
            mail,
            Panel::Error,
            |a| Ok(Panel::Endpoint(sieve::site(&a)?)),
            None,
        );
    }
    fn sieve_endpoint(self, mail: Mailbox, site: Site) -> AnyView {
        let host = RwSignal::new_local(site.host);
        let port = RwSignal::new_local(site.port.to_string());
        let mode = RwSignal::new_local(site.security);
        let cycle = move || {
            mode.update(|m| {
                *m = match m {
                    Security::Starttls => Security::Tls,
                    Security::Tls => Security::PlainLocal,
                    Security::PlainLocal => Security::Starttls,
                }
            })
        };
        let embedded = self.embedded.get_untracked();
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            {(!embedded).then(|| view!{DialogTitle{{text("mail-sieve-title")}}}.into_view())}
            text(class="mail-org-help"){{text("mail-sieve-explain")}}
            {field("mail-sieve-host",host)} {field("mail-sieve-port",port)}
            row(class="mail-org-controls"){text{{text("mail-sieve-security")}} Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|cycle()){{move ||text(match mode.get(){Security::Starttls=>"mail-sieve-starttls",Security::Tls=>"mail-sieve-tls",Security::PlainLocal=>"mail-sieve-plain"})}}}
            Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||mail.offline.get()),on:click=move |_|{
                let Ok(port)=port.get_untracked().trim().parse::<u16>() else {self.notice.set(text("mail-sieve-invalid-port"));return};
                let endpoint=Site{host:host.get_untracked(),port,security:mode.get_untracked()};
                self.sieve_task(mail,Panel::Endpoint(endpoint.clone()),move|a|{
                    let at=sieve::configure(&a,endpoint)?;let listing=sieve::list(&a,&at)?;Ok(Panel::List(at,listing))
                },None)
            }){{text("mail-sieve-connect")}}
        }})
    }
    fn sieve_list(self, mail: Mailbox, site: Site, listing: Listing) -> AnyView {
        let at = StoredValue::new_local(site);
        let values = StoredValue::new_local(listing);
        let inventory = values.get_value();
        let implementation = format!(
            "{} · ManageSieve {}",
            inventory.implementation, inventory.version
        );
        let capabilities = format!(
            "{} · {}",
            text("mail-sieve-extensions"),
            inventory.extensions.join(", ")
        );
        let active = format!(
            "{} · {}",
            text("mail-sieve-active"),
            inventory
                .active
                .name
                .as_deref()
                .unwrap_or(&text("mail-sieve-none"))
        );
        let options = paged(inventory.scripts, move |s| {
            let n = s.name.clone();
            let visible = n.clone();
            AnyView::new(
                view! {Button(variant=ButtonVariant::Ghost,class="mail-org-option",on:click=move |_|{
                    let site=at.get_value();let listing=values.get_value();let name=n.clone();
                    self.sieve_task(mail,Panel::List(site.clone(),listing.clone()),move|a|{
                        let source=sieve::get(&a,&site,&name)?;
                        Ok(Panel::Editor(Box::new(Editor{site,listing,label:sieve::revision_label(&name).to_owned(),original:Some((name,source.clone())),source})))
                    },None)
                }){{visible}}},
            )
        });
        let embedded = self.embedded.get_untracked();
        let capabilities_open = RwSignal::new_local(false);
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            {(!embedded).then(|| view!{DialogTitle{{text("mail-sieve-title")}}}.into_view())}
            text{{active}}
            {button("mail-sieve-capabilities",move||capabilities_open.update(|v|*v = !*v))}
            {move||capabilities_open.get().then(||view!{column{text(class="mail-org-help"){{implementation.clone()}} text(class="mail-org-help"){{capabilities.clone()}}}})}
            {options}
            row(class="mail-org-controls"){
                {button("mail-sieve-new",move||self.show(Dialog::Sieve(Panel::Editor(Box::new(Editor{site:at.get_value(),listing:values.get_value(),original:None,label:String::new(),source:"keep;".into()})))))}
                {inventory.rollback.then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||mail.offline.get()),on:click=move |_|{
                    let site=at.get_value();let listing=values.get_value();
                    self.sieve_task(mail,Panel::List(site.clone(),listing.clone()),move|a|{
                        let next=sieve::rollback(&a,&site,&listing.active.token()?)?;Ok(Panel::List(site,next))
                    },Some("mail-sieve-restored"))
                }){{text("mail-sieve-rollback")}}}))}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||mail.offline.get()),on:click=move |_|{
                    let site=at.get_value();
                    self.sieve_task(mail,Panel::List(site.clone(),values.get_value()),move|a|{let next=sieve::list(&a,&site)?;Ok(Panel::List(site,next))},None)
                }){{text("mail-sieve-reload")}}
                {button("mail-sieve-endpoint",move||self.open_sieve(mail))}
            }
        }})
    }
    fn sieve_editor(self, mail: Mailbox, initial: Editor) -> AnyView {
        let label = RwSignal::new_local(initial.label.clone());
        let source = RwSignal::new_local(initial.source.replace("\r\n", "\n"));
        let initial = StoredValue::new_local(initial);
        let capture = move || {
            let mut editor = initial.get_value();
            editor.label = label.get_untracked();
            editor.source = source.get_untracked();
            editor
        };
        let source_input = NodeRef::new();
        let source_label = NodeRef::new();
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            DialogTitle{{text("mail-sieve-edit")}}
            {field("mail-sieve-name",label)}
            FormField(
                label = text("mail-sieve-source"),
                label_ref = source_label,
                for_control = source_input,
            ) {
                TextareaField(
                    node_ref = source_input,
                    labelled_by = source_label,
                    class = "mail-template-editor",
                    label = text("mail-sieve-source"),
                    value = Binding::controlled(Signal::derive_local(move || source.get()), move |v| source.set(v)),
                )
            }
            row(class="mail-org-controls"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||mail.offline.get()),on:click=move |_|{
                    let mut editor=capture();let fallback=Panel::Editor(Box::new(editor.clone()));
                    self.sieve_task(mail,fallback,move|a|{editor.listing.warning=sieve::check(&a,&editor.site,&editor.source)?;Ok(Panel::Editor(Box::new(editor)))},Some("mail-sieve-valid"))
                }){{text("mail-sieve-check")}}
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||mail.offline.get()),on:click=move |_|{
                    let editor=capture();let fallback=Panel::Editor(Box::new(editor.clone()));
                    self.sieve_task(mail,fallback,move|a|{
                        let (choice,body)=match editor.original{
                            Some((name,original)) if sieve::revision_label(&name)==editor.label && original.replace("\r\n","\n")==editor.source=>(Selection::Existing(name),original),
                            _=>(Selection::Revision(editor.label),editor.source)
                        };
                        let next=sieve::apply(&a,&editor.site,&editor.listing.active.token()?,choice,&body)?;
                        Ok(Panel::List(editor.site,next))
                    },Some("mail-sieve-enabled"))
                }){{text("mail-sieve-enable")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|{let state=initial.get_value();self.show(Dialog::Sieve(Panel::List(state.site,state.listing)))}){{text("mail-rules-back")}}
            }
        }})
    }
    pub(super) fn sieve_view(self, mail: Mailbox, panel: Panel) -> AnyView {
        match panel {
            Panel::Loading(_) => AnyView::new(view! {
                row(class="mail-org-controls") {
                    Spinner(size = 14.0)
                    text(class="mail-org-help"){{text("mail-rules-loading")}}
                }
            }),
            Panel::Error => button("mail-sieve-endpoint", move || self.open_sieve(mail)),
            Panel::Endpoint(site) => self.sieve_endpoint(mail, site),
            Panel::List(site, list) => self.sieve_list(mail, site, list),
            Panel::Editor(editor) => self.sieve_editor(mail, *editor),
        }
    }
}
