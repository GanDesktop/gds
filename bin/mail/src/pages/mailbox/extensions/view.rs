use super::*;
use crate::entities::extensions::{API_VERSION, Action};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::InputFieldProps,
};

impl Panel {
    fn button(self, label: String, disabled: bool, click: impl Fn() + 'static) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||disabled||self.busy.get()),on:click=move |_|click()){{label}}},
        )
    }
    fn info(value: String) -> AnyView {
        AnyView::new(
            view! {text(class="mail-calendar-caption",a11y:role=Role::Paragraph,a11y:label=value.clone()){{value}}},
        )
    }
    fn card(self, row: Installed) -> AnyView {
        let name = format!(
            "{} · {} · API {}",
            row.package.name, row.package.version, row.package.api_version
        );
        let state = text(if !row.package.compatible() {
            "mail-ext-incompatible"
        } else if row.enabled {
            "mail-ext-enabled"
        } else {
            "mail-ext-disabled"
        });
        let copy = row.clone();
        let enabled = self.button(
            text(if row.enabled {
                "mail-ext-disable"
            } else {
                "mail-ext-enable"
            }),
            !row.package.compatible(),
            move || self.set(&copy, None, !copy.enabled),
        );
        let permissions = [
            (
                Permission::ReadHeaders,
                row.read_headers,
                "mail-ext-grant-read",
                "mail-ext-revoke-read",
            ),
            (
                Permission::SendMail,
                row.send_mail,
                "mail-ext-grant-send",
                "mail-ext-revoke-send",
            ),
        ]
        .into_iter()
        .filter(|(p, _, _, _)| row.package.requests(*p))
        .map(|(p, current, grant, revoke)| {
            let item = row.clone();
            self.button(
                text(if current { revoke } else { grant }),
                false,
                move || self.set(&item, Some(p), !current),
            )
        })
        .collect::<Vec<_>>();
        let actions = row
            .package
            .actions
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let missing = self.selected.with_value(|h| h.is_none())
                    && a.requires(Permission::ReadHeaders);
                let no_sender = matches!(a, Action::SendTemplate { .. })
                    && !self.account.with_value(|a| a.has_outgoing());
                let item = row.clone();
                self.button(
                    a.label().to_owned(),
                    !row.allowed(a) || missing || no_sender,
                    move || self.preview(&item, i),
                )
            })
            .collect::<Vec<_>>();
        AnyView::new(view! {column(class="mail-agenda-row"){
            text(class="mail-calendar-title",a11y:role=Role::Heading,a11y:label=name.clone()){{name}}
            {Self::info(format!("{} · {state}",row.package.id))}
            row(class="mail-calendar-tools"){{enabled}{permissions}}
            row(class="mail-calendar-tools"){{actions}}
        }})
    }
    fn details(self, r: Review) -> AnyView {
        let lines = match &r {
            Review::Install(_, p) => {
                let mut v = vec![
                    format!("{} · {} · API {}", p.name, p.version, p.api_version),
                    p.id.clone(),
                ];
                if !p.compatible() {
                    v.push(format!(
                        "{} · API {API_VERSION}",
                        text("mail-ext-incompatible")
                    ))
                }
                if p.requests(Permission::ReadHeaders) {
                    v.push(text("mail-ext-perm-read"))
                }
                if p.requests(Permission::SendMail) {
                    v.push(text("mail-ext-perm-send"))
                }
                v.extend(p.actions.iter().map(|a| a.label().to_owned()));
                v
            }
            Review::Action {
                preview: Preview::Headers(lines),
                ..
            } => lines
                .iter()
                .map(|(f, v)| format!("{}: {v}", f.name()))
                .collect(),
            Review::Action {
                preview: Preview::Mail { to, subject, body },
                ..
            } => vec![
                format!(
                    "{} {}",
                    text("mail-ext-from"),
                    self.account
                        .with_value(|a| a.sender_address())
                        .unwrap_or_default()
                ),
                format!("{} {to}", text("mail-ext-to")),
                subject.clone(),
                body.clone(),
            ],
        };
        let action = match &r {
            Review::Install(..) => Some("mail-ext-install"),
            Review::Action {
                preview: Preview::Mail { .. },
                ..
            } => Some("mail-ext-confirm-send"),
            _ => None,
        };
        AnyView::new(view! {column(class="mail-agenda-row"){
            {lines.into_iter().map(Self::info).collect::<Vec<_>>()}
            row(class="mail-calendar-tools"){
                {action.map(|key|self.button(text(key),false,move||self.confirm(r.clone())))}
                {self.button(text("mail-file-cancel"),false,move||self.review.set(None))}
            }
        }})
    }
    pub(super) fn view(self) -> AnyView {
        let window = try_use_window();
        let account = self
            .account
            .with_value(|a| a.sender_address().or_else(|| a.identity()));
        AnyView::new(view! {column(class="mail-agenda"){
            row(class="mail-agenda-bar"){text(class="mail-agenda-title"){{text("mail-ext-title")}}
                {self.button(text("mail-close"),false,move||{if let Some(w)=&window{w.close()}})}
            }
            scroll(class="mail-agenda-rows"){column(class="mail-agenda-row"){
                {account.map(Self::info)}
                {Self::info(text("mail-ext-explanation"))}
                InputField(label=text("mail-ext-file"),value=self.path,compact=true){}
                row(class="mail-calendar-tools"){
                    {self.button(text("mail-ext-choose"),false,move||self.choose())}
                    {self.button(text("mail-ext-review"),false,move||self.review_package())}
                }
                text(class="mail-search-status",a11y:role=Role::Status,a11y:label=move||self.status.get()){{move||self.status.get()}}
                {move||self.review.get().map(|r|self.details(r))}
                {move||self.rows.get().into_iter().map(|row|self.card(row)).collect::<Vec<_>>()}
            }}
        }})
    }
}
