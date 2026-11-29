use super::{Dialog, Mailbox, Organize, text};
use crate::features::transport::{
    Account,
    rules::{self, Definition, Effect, Preview, Rule, Run},
};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::DialogTitleProps,
    field::InputFieldProps,
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[derive(Clone)]
pub(super) enum Panel {
    Loading(uuid::Uuid),
    Error,
    List(Vec<Rule>),
    Editor(Option<Rule>),
    Preview(Preview),
    History(Vec<Run>),
    Delete(Rule),
}

fn small(label: String, action: impl Fn() + 'static) -> AnyView {
    AnyView::new(
        view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|action()){{label}}},
    )
}
fn field(key: &str, value: RwSignal<String, LocalStorage>) -> AnyView {
    let label = text(key);
    AnyView::new(view! {row(class="mail-rule-field"){
        text(class="mail-rule-field-label"){{label.clone()}}
        box(class="mail-rule-field-input"){ InputField(label=label,value=Binding::controlled(Signal::derive_local(move||value.get()),move|v|value.set(v))) {} }
    }})
}
fn toggle(
    value: RwSignal<bool, LocalStorage>,
    when_true: &'static str,
    when_false: &'static str,
) -> AnyView {
    AnyView::new(
        view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|value.update(|v|*v = !*v)){{move||text(if value.get(){when_true}else{when_false})}}},
    )
}
fn paged<T: 'static>(items: Vec<T>, draw: impl Fn(&T) -> AnyView + 'static) -> AnyView {
    const PAGE: usize = 25;
    let count = items.len();
    let items = StoredValue::new_local(items);
    let offset = RwSignal::new_local(0usize);
    AnyView::new(view! {column(class="mail-org-dialog-content"){
        scroll(class="mail-folder-scroll"){column(class="mail-org-dialog-content"){
            {move||items.with_value(|v|v.iter().skip(offset.get()).take(PAGE).map(&draw).collect::<Vec<_>>())}
        }}
        {(count>PAGE).then(||view!{row(class="mail-org-controls"){
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||offset.get()==0),on:click=move |_|offset.update(|n|*n=n.saturating_sub(PAGE))){{text("mail-rules-prev")}}
            text{{move||format!("{}–{} / {}",offset.get()+1,(offset.get()+PAGE).min(count),count)}}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||offset.get()+PAGE>=count),on:click=move |_|offset.update(|n|*n+=PAGE)){{text("mail-rules-next")}}
        }})}
    }})
}
fn action_name(e: &Effect) -> String {
    let (k, v) = e.parts();
    format!(
        "{} · {v}",
        text(if k == "tag" {
            "mail-rules-tag"
        } else {
            "mail-rules-move"
        })
    )
}

impl Organize {
    fn rules_task(
        self,
        mail: Mailbox,
        work: impl FnOnce(Account) -> anyhow::Result<Panel> + Send + 'static,
    ) {
        let id = uuid::Uuid::new_v4();
        self.show(Dialog::Rules(Panel::Loading(id)));
        let account = mail.account.get_value();
        mail.run_blocking(
            "Incoming mail rules",
            move || work(account),
            move |result| {
                if !self.dialog.with_untracked(
                    |d| matches!(d,Some(Dialog::Rules(Panel::Loading(active))) if *active==id),
                ) {
                    return;
                }
                match result {
                    Ok(panel) => {
                        if matches!(panel, Panel::History(_)) {
                            mail.reload_list(false);
                        }
                        self.show(Dialog::Rules(panel));
                    }
                    Err(e) => {
                        self.show(Dialog::Rules(Panel::Error));
                        self.error(mail, e);
                    }
                }
            },
        );
    }
    pub(super) fn open_rules(self, mail: Mailbox) {
        self.rules_task(mail, |a| Ok(Panel::List(rules::list(&a)?)));
    }
    fn rule_order(self, mail: Mailbox, id: String, position: usize) {
        self.rules_task(mail, move |a| {
            rules::position(&a, &id, position)?;
            Ok(Panel::List(rules::list(&a)?))
        });
    }
    fn editor(self, mail: Mailbox, rule: Option<Rule>) -> AnyView {
        let enabled = RwSignal::new_local(rule.as_ref().is_none_or(|r| r.enabled));
        let id = rule.as_ref().map(|r| r.id.clone());
        let d = rule.map(|r| r.definition).unwrap_or_default();
        let name = RwSignal::new_local(d.name);
        let sender = RwSignal::new_local(d.sender);
        let recipient = RwSignal::new_local(d.recipient);
        let subject = RwSignal::new_local(d.subject);
        let any = RwSignal::new_local(d.any);
        let stop = RwSignal::new_local(d.stop);
        let moving = RwSignal::new_local(matches!(d.action, Effect::Move(_)));
        let target = RwSignal::new_local(d.action.parts().1.to_owned());
        let choose = move || {
            let id = id.clone();
            let target = target.get_untracked();
            let d = Definition {
                name: name.get_untracked(),
                sender: sender.get_untracked(),
                recipient: recipient.get_untracked(),
                subject: subject.get_untracked(),
                any: any.get_untracked(),
                stop: stop.get_untracked(),
                action: if moving.get_untracked() {
                    Effect::Move(target)
                } else {
                    Effect::Tag(target)
                },
            };
            if let Err(e) = mail
                .account
                .with_value(|a| a.incoming_key())
                .and_then(|key| d.clone().normalized(&key))
            {
                self.error(mail, e);
                return;
            }
            let enabled = enabled.get_untracked();
            self.rules_task(mail, move |a| {
                rules::save(&a, id.as_deref(), d, enabled)?;
                Ok(Panel::List(rules::list(&a)?))
            });
        };
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            DialogTitle{{text("mail-rules-edit")}}
            scroll(class="mail-folder-scroll"){column(class="mail-org-dialog-content"){
                {field("mail-rules-name",name)}{toggle(any,"mail-rules-any","mail-rules-all")}
                {field("mail-rules-sender",sender)}{field("mail-rules-recipient",recipient)}{field("mail-rules-subject",subject)}
                {toggle(moving,"mail-rules-move","mail-rules-tag")}
                {field("mail-rules-target",target)}
                row(class="mail-org-controls"){{toggle(enabled,"mail-rules-on","mail-rules-off")}{toggle(stop,"mail-rules-stop","mail-rules-continue")}}
            }}
            row(class="mail-org-controls"){{small(text("mail-org-save"),choose)}{small(text("mail-rules-back"),move||self.open_rules(mail))}}
        }})
    }

    pub(super) fn rule_view(self, mail: Mailbox, panel: Panel) -> AnyView {
        let back = || small(text("mail-rules-back"), move || self.open_rules(mail));
        match panel {
            Panel::Error => AnyView::new(
                view! {column(class="mail-org-dialog-content"){DialogTitle{{text("mail-rules-title")}}{back()}}},
            ),
            Panel::Loading(_) => AnyView::new(view! {text{{text("mail-rules-loading")}}}),
            Panel::Editor(rule) => self.editor(mail, rule),
            Panel::List(items) => {
                let count = items.len();
                let rows=items.into_iter().enumerate().map(|(n,r)|{
                    let summary=format!("{}. {} · {}",n+1,r.definition.name,text(if r.enabled{"mail-rules-on"}else{"mail-rules-off"}));
                    let action=action_name(&r.definition.action);
                    let up=r.id.clone();let down=r.id.clone();let edit=r.clone();
                    AnyView::new(view!{column(class="mail-org-dialog-content"){
                        text{{summary}} text(class="mail-org-help"){{action}}
                        row(class="mail-org-controls"){
                            {small(text("mail-rules-edit"),move||self.show(Dialog::Rules(Panel::Editor(Some(edit.clone())))))}
                            {(n>0).then(||small(text("mail-rules-up"),move||self.rule_order(mail,up.clone(),n)))}
                            {(n+1<count).then(||small(text("mail-rules-down"),move||self.rule_order(mail,down.clone(),n+2)))}
                            {small(text("mail-rules-delete"),move||self.show(Dialog::Rules(Panel::Delete(r.clone()))))}
                        }
                    }})
                }).collect::<Vec<_>>();
                let folder = mail.active_folder.get_untracked();
                AnyView::new(view! {column(class="mail-org-dialog-content"){
                    DialogTitle{{text("mail-rules-title")}}
                    text(class="mail-org-help"){{text("mail-rules-help")}}
                    row(class="mail-org-controls"){
                        {small(text("mail-rules-new"),move||self.show(Dialog::Rules(Panel::Editor(None))))}
                        {small(text("mail-rules-preview"),move||{let f=folder.clone();self.rules_task(mail,move|a|Ok(Panel::Preview(rules::preview(&a,&f)?)));})}
                        {small(text("mail-rules-history"),move||self.rules_task(mail,|a|Ok(Panel::History(rules::history(&a)?))))}
                    }
                    scroll(class="mail-folder-scroll"){column(class="mail-org-dialog-content"){{rows}}}
                }})
            }
            Panel::Delete(rule) => {
                let title = rule.definition.name;
                AnyView::new(view! {column(class="mail-org-dialog-content"){
                    DialogTitle{{text("mail-rules-delete")}} text{{title}}
                    row(class="mail-org-controls"){{small(text("mail-rules-delete"),move||{let id=rule.id.clone();self.rules_task(mail,move|a|{rules::delete(&a,&id)?;Ok(Panel::List(rules::list(&a)?))});})}{back()}}
                }})
            }
            Panel::Preview(p) => {
                let summary = format!(
                    "{} · {} {}",
                    p.folder,
                    p.hits.len(),
                    text("mail-rules-matches")
                );
                let fresh = p.hits.iter().any(|h| !h.recorded);
                let lines = paged(p.hits, |h| {
                    let title = format!("{} · {}", h.uid, h.subject);
                    let line = format!(
                        "{} · {}{}",
                        h.rule_name,
                        action_name(&h.action),
                        if h.recorded {
                            format!(" · {}", text("mail-rules-recorded"))
                        } else {
                            String::new()
                        }
                    );
                    AnyView::new(view! {column{text{{title}}text(class="mail-org-help"){{line}}}})
                });
                AnyView::new(view! {column(class="mail-org-dialog-content"){
                    DialogTitle{{text("mail-rules-preview")}} text{{summary}}
                    {lines}
                    row(class="mail-org-controls"){ {fresh.then(||small(text("mail-rules-apply"),move||{
                        let id=p.id.clone();let online=!mail.offline.get_untracked();
                        self.rules_task(mail,move|a|{rules::apply(&a,&id,online)?;Ok(Panel::History(rules::history(&a)?))});
                    }))}{back()}}
                }})
            }
            Panel::History(items) => {
                let empty = items.is_empty();
                let lines = paged(items, |r| {
                    let title =
                        format!("{} · {} #{} · {}", r.rule_name, r.folder, r.uid, r.subject);
                    let trigger = text(if r.trigger == "manual" {
                        "mail-rules-manual"
                    } else {
                        "mail-rules-arrival"
                    });
                    let result = text(match r.state.as_str() {
                        "applied" => "mail-org-applied",
                        "pending" | "dispatching" => "mail-org-pending",
                        "conflict" => "mail-org-conflict",
                        "failed" => "mail-org-failed",
                        "reviewed" | "uncertain" => "mail-org-uncertain",
                        _ => "mail-rules-skipped",
                    });
                    let when = chrono::DateTime::from_timestamp(r.created, 0)
                        .map(|v| {
                            v.with_timezone(&chrono::Local)
                                .format("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_default();
                    let detail = format!(
                        "{when} · {trigger} · {result} · {} · {} {}",
                        text(if r.kind == "tag" {
                            "mail-rules-tag"
                        } else {
                            "mail-rules-move"
                        }),
                        r.target,
                        r.detail
                    );
                    AnyView::new(view! {column{text{{title}}text(class="mail-org-help"){{detail}}}})
                });
                AnyView::new(view! {column(class="mail-org-dialog-content"){
                    DialogTitle{{text("mail-rules-history")}}
                    {empty.then(||view!{text{{text("mail-rules-history-empty")}}})}
                    {lines}
                    {back()}
                }})
            }
        }
    }
}
