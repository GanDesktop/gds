use super::{Dialog, Mailbox, Organize, Targets, actions, text};
use crate::entities::inbox::labels::{COLORS, Choices, Scope, Tag as LabelTag, change};
use gds::ui::{
    SelectFieldProps, SelectOption, TagProps, TagSize,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::DialogTitleProps,
    field::InputFieldProps,
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

pub(super) fn scope_name(scope: Scope) -> String {
    text(match scope {
        Scope::Local => "mail-label-local",
        Scope::Keyword => "mail-label-keyword",
        Scope::Gmail => "mail-label-gmail",
    })
}
fn color_name(color: &str) -> String {
    text(&format!("mail-label-color-{color}"))
}
fn label_color_css(color: &str) -> &'static str {
    match color {
        "red" => "var(--gds-error)",
        "orange" => "color-mix(in srgb, var(--gds-warning) 60%, var(--gds-error) 40%)",
        "yellow" => "var(--gds-warning)",
        "green" => "var(--gds-success)",
        "blue" => "var(--gds-primary)",
        "purple" => "color-mix(in srgb, var(--gds-primary) 55%, var(--gds-error) 45%)",
        _ => "var(--gds-muted-foreground)",
    }
}

pub(in crate::pages::mailbox) fn chips(tags: &[LabelTag], show_scope: bool) -> Option<AnyView> {
    if tags.is_empty() {
        return None;
    }
    let chips = tags
        .iter()
        .map(|tag| {
            let label = format!(
                "{} · {} · {}",
                tag.name,
                scope_name(tag.scope),
                color_name(&tag.color)
            );
            let mut name = tag.name.clone();
            if show_scope {
                name.push_str(" · ");
                name.push_str(&scope_name(tag.scope));
            }
            if tag.pending {
                name.push_str(" …");
            }
            AnyView::new(view! {
                Tag(
                    size = TagSize::Xs,
                    outline = true,
                    dot_color = Signal::stored_local(Some(label_color_css(&tag.color).to_owned())),
                    class = "mail-label-chip",
                    a11y:label = label,
                ) {{name}}
            })
        })
        .collect::<Vec<_>>();
    Some(AnyView::new(
        view! {row(class="mail-label-chips") {{chips}}},
    ))
}

fn picker(label: &'static str, value: RwSignal<String>, options: Vec<SelectOption>) -> AnyView {
    AnyView::new(view! {
        SelectField(
            value = Binding::controlled(Signal::derive_local(move || value.get()), move |v| value.set(v)),
            options = options,
            label = text(label),
        )
    })
}

impl Organize {
    pub(super) fn show_labels(self, mail: Mailbox, target: Targets) {
        let account = mail.account.get_value();
        let source = target.clone();
        self.busy.set(true);
        mail.tasks.run_blocking(
            "Read labels of selected messages",
            move || actions::labels(&account, &source.folder, source.epoch, &source.uids),
            move |r| {
                self.busy.set(false);
                match r {
                    Ok(choices) => self.show(Dialog::Labels(target, choices)),
                    Err(e) => self.error(mail, e),
                }
            },
        );
    }

    pub(super) fn label_view(self, mail: Mailbox, target: Targets, choices: Choices) -> AnyView {
        let count = choices.total as i64;
        let scope = RwSignal::new("local".to_owned());
        let name = RwSignal::new(String::new());
        let color = RwSignal::new("blue".to_owned());
        let all = [Scope::Local, Scope::Keyword, Scope::Gmail];
        let scopes: Vec<SelectOption> = all
            .map(|s| SelectOption::new(s.key(), scope_name(s)))
            .to_vec();
        let colors: Vec<SelectOption> = COLORS
            .map(|c| SelectOption::new(c, color_name(c)).swatch(label_color_css(c)))
            .to_vec();
        let caps = match choices.policy {
            None => text("mail-label-unknown"),
            Some(p) => {
                let keywords = if !p.writable {
                    text("mail-label-readonly")
                } else if p.permanent.iter().any(|v| v == r"\*") {
                    text("mail-label-arbitrary")
                } else {
                    let keys = p
                        .permanent
                        .into_iter()
                        .filter(|v| !v.starts_with('\\'))
                        .collect::<Vec<_>>();
                    if keys.is_empty() {
                        text("mail-label-no-keywords")
                    } else {
                        keys.join(", ")
                    }
                };
                let gmail = text(if p.gmail && p.writable {
                    "mail-label-yes"
                } else {
                    "mail-label-no"
                });
                gds::t_untracked!(
                    "mail-label-policy",
                    keywords = keywords.as_str(),
                    gmail = gmail.as_str()
                )
            }
        };
        let selected = target.clone();
        let rows = choices.labels.into_iter().map(|choice| {
            let tag = choice.tag;
            let label = format!("{} · {} ({}/{})", tag.name, scope_name(tag.scope), choice.selected, count);
            let dot_css = label_color_css(&tag.color);
            let s = tag.scope;
            let title = tag.name.clone();
            let c = tag.color.clone();
            let editable = s.name(&title).is_ok();
            view! {row(class="mail-label-choice") {
                box(class="gds-select-option__swatch", style:background-color=dot_css, a11y:hidden=true) {}
                Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost, disabled=!editable,
                    on:click=move |_| { scope.set(s.key().to_owned()); color.set(c.clone()); name.set(title.clone()); }) {{label}}
            }}.into_view()
        }).collect::<Vec<_>>();
        let apply = move |add: bool| {
            let scope = all
                .into_iter()
                .find(|s| s.key() == scope.get_untracked())
                .unwrap_or(Scope::Local);
            let name = name.get_untracked();
            let color = color.get_untracked();
            match change(scope, &name, add) {
                Err(e) => self.error(mail, e),
                Ok(action) => {
                    let a = mail.account.get_value();
                    let target = selected.clone();
                    self.busy.set(true);
                    mail.tasks.run_blocking(
                        "Save label color",
                        move || actions::label_color(&a, scope, &name, &color),
                        move |r| {
                            self.busy.set(false);
                            match r {
                                Ok(()) => self.submit(mail, target, action),
                                Err(e) => self.error(mail, e),
                            }
                        },
                    );
                }
            }
        };
        let remove = apply.clone();
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            DialogTitle {{text("mail-label-title")}}
            text(class="mail-org-help") {{gds::t_untracked!("mail-label-selection",count=count)}}
            text(class="mail-org-help") {{caps}}
            scroll(class="mail-label-saved") {column {{rows}}}
            {picker("mail-label-scope",scope,scopes)}
            InputField(value=Binding::controlled(Signal::derive_local(move ||name.get()),move|v|name.set(v)),label=text("mail-label-name"),placeholder=text("mail-label-name")) {}
            {picker("mail-label-color",color,colors)}
            text(class="mail-org-help") {{text("mail-label-note")}}
            row(class="mail-label-buttons"){
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get() || name.with(|v|v.trim().is_empty())),
                    on:click=move |_|apply(true)) {{text("mail-label-add")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get() || name.with(|v|v.trim().is_empty())),
                    on:click=move |_|remove(false)) {{text("mail-label-remove")}}
            }
        }})
    }
}
