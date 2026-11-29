//! Display and account notification preferences for the native mail workspace.
mod display;
mod seen;
use super::{Mailbox, text};
use crate::features::workspace::{self as prefs, Change, Layout, Mode, Notice, Notices, Timing};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::InputFieldProps,
};
pub(super) use seen::Seen;
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy)]
pub(super) struct Panel {
    display: display::Panel,
    pub(super) layout: RwSignal<Layout>,
    pub(super) can_split: Signal<bool, LocalStorage>,
    pub(super) split: Signal<bool, LocalStorage>,
    open: RwSignal<bool, LocalStorage>,
    notices: RwSignal<Notices>,
    error: RwSignal<String>,
    seconds: RwSignal<String, LocalStorage>,
}
impl Panel {
    pub(super) fn new(width: Signal<f32, LocalStorage>) -> Self {
        let saved = prefs::layout();
        let error = saved
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_default();
        let layout = saved.unwrap_or_default();
        let can_split = Signal::derive_local(move || width.get() >= 820.);
        let layout = RwSignal::new(layout);
        let split = Signal::derive_local(move || {
            can_split.get()
                && layout
                    .get()
                    .split
                    .unwrap_or_else(|| width.get() >= gds::ui::window::WIDE_WIDTH)
        });
        Self {
            display: display::Panel::new(),
            layout,
            can_split,
            split,
            open: RwSignal::new_local(false),
            notices: RwSignal::new(Default::default()),
            error: RwSignal::new(error),
            seconds: RwSignal::new_local(layout.get_untracked().seconds.to_string()),
        }
    }
    pub(super) fn flex(self, subject: bool) -> Option<String> {
        let p = self.layout.get();
        (self.can_split.get() && !self.split.get())
            .then(|| format!("{} 1 0%", if subject { p.subject } else { 100 - p.subject }))
    }
    pub(super) fn date_width(self) -> Option<String> {
        let p = self.layout.get();
        (self.can_split.get() && !self.split.get()).then(|| {
            let display = prefs::display::current();
            let width = if display.dates == gds::ui::time::Format::Absolute {
                let minimum = f32::from(display.font_size)
                    * if matches!(
                        display.region.unwrap_or_else(|| display.language()),
                        gds::i18n::Language::English
                    ) {
                        10.75
                    } else {
                        9.
                    };
                f32::from(p.date).max(minimum)
            } else {
                f32::from(p.date)
            };
            format!("{width}px")
        })
    }
    pub(super) fn panel_size(self, mail: Mailbox, first: f64) {
        let n = first.round() as u16;
        if (32..=56).contains(&n) && n != self.layout.get_untracked().pane {
            self.change(mail, Change::Pane(n));
        }
    }
    pub(super) fn change(self, mail: Mailbox, c: Change) {
        match prefs::update(c) {
            Ok(p) => {
                self.layout.set(p);
                self.error.set(String::new());
                if matches!(c, Change::Mode(_)) {
                    mail.mode.set(p.mode);
                    mail.render_notice.set(None);
                }
                if matches!(c, Change::Zoom(_)) {
                    mail.zoom.set(p.zoom);
                }
                if matches!(c, Change::Split(_)) && !self.split.get_untracked() {
                    mail.showing_reader.set(false);
                    mail.restore_list();
                }
            }
            Err(e) => {
                self.error.set(e.to_string());
                mail.status.set(e.to_string());
            }
        }
    }
    pub(super) fn show(self, mail: Mailbox) {
        self.error.set(String::new());
        match prefs::layout() {
            Ok(l) => {
                self.layout.set(l);
                self.seconds.set(l.seconds.to_string());
            }
            Err(e) => self.error.set(e.to_string()),
        }
        if let Ok(k) = mail.account.with_value(|a| a.incoming_key()) {
            match prefs::notices(&k) {
                Ok(n) => self.notices.set(n),
                Err(e) => self.error.set(e.to_string()),
            }
        }
        self.open.set(true);
    }
    fn notice(self, mail: Mailbox, kind: Notice) {
        let Ok(id) = mail.account.with_value(|a| a.incoming_key()) else {
            return;
        };
        match prefs::set_notice(&id, kind, !self.notices.get_untracked().allows(kind)) {
            Ok(n) => {
                self.notices.set(n);
                self.error.set(String::new());
            }
            Err(e) => self.error.set(e.to_string()),
        }
    }
    pub(super) fn is_open(self) -> bool {
        self.open.get() || self.display.visible()
    }
    pub(super) fn show_display(self) {
        self.display.show()
    }
    pub(super) fn display_dialog(self) -> AnyView {
        self.display.view()
    }
    pub(super) fn dialog(self, mail: Mailbox) -> AnyView {
        let layouts = move || {
            [
                (Some(false), "mail-work-list"),
                (Some(true), "mail-work-split"),
                (None, "mail-work-adaptive"),
            ]
            .map(|(v, k)| {
                option(
                    k,
                    move || self.layout.get().split == v,
                    move || self.change(mail, Change::Split(v)),
                )
            })
            .into_iter()
            .collect::<Vec<_>>()
        };
        let modes = move || {
            [
                (Mode::Original, "mail-original"),
                (Mode::Simple, "mail-simple"),
                (Mode::Text, "mail-text"),
                (Mode::Passages, "mail-read-passages"),
            ]
            .map(|(v, k)| {
                option(
                    k,
                    move || self.layout.get().mode == v,
                    move || self.change(mail, Change::Mode(v)),
                )
            })
            .into_iter()
            .collect::<Vec<_>>()
        };
        let times = move || {
            [
                (Timing::Manual, "mail-work-manual"),
                (Timing::Immediate, "mail-work-immediate"),
                (Timing::Delayed, "mail-work-delayed"),
            ]
            .map(|(v, k)| {
                option(
                    k,
                    move || self.layout.get().timing == v,
                    move || self.change(mail, Change::Timing(v)),
                )
            })
            .into_iter()
            .collect::<Vec<_>>()
        };
        let account = mail
            .account
            .with_value(|a| a.incoming_key().ok().and_then(|_| a.identity()));
        let notices = move || {
            [
                (Notice::Arrivals, "mail-work-arrivals"),
                (Notice::Watched, "mail-work-watched"),
                (Notice::Reminders, "mail-reminder-title"),
            ]
            .map(|(v, k)| {
                option(
                    k,
                    move || self.notices.get().allows(v),
                    move || self.notice(mail, v),
                )
            })
            .into_iter()
            .collect::<Vec<_>>()
        };
        let background = move || {
            zgui::reactive::use_local_context::<super::desktop::Host>().map(|host|{
            if host.can_background() {
                option("mail-work-background",move||self.layout.get().background,move||self.change(mail,Change::Background(!self.layout.get_untracked().background)))
            } else {
                AnyView::new(view!{text(class="mail-org-help"){{text("mail-work-background-unavailable")}}})
            }
        })
        };
        AnyView::new(
            view! {ModalDialog(open=self.open,size=DialogSize::Md){column(class="mail-folder-dialog"){
                DialogTitle{{text("mail-workspace-title")}}
                scroll(class="mail-workspace-scroll"){column(class="mail-org-dialog-content"){
                    text{{text("mail-work-layout")}}row(class="mail-org-controls"){{layouts()}}
                    {adjust("mail-work-subject",move||self.layout.get().subject,30,85,5,"%",move|v|self.change(mail,Change::Subject(v)))}
                    {adjust("mail-work-date",move||self.layout.get().date,80,200,10," px",move|v|self.change(mail,Change::Date(v)))}
                    text{{text("mail-work-mode")}}row(class="mail-org-controls"){{modes()}}
                    {adjust("mail-work-zoom",move||self.layout.get().zoom,50,300,25,"%",move|v|self.change(mail,Change::Zoom(v)))}
                    text{{text("mail-work-timing")}}row(class="mail-org-controls"){{times()}}
                    {move||(self.layout.get().timing==Timing::Delayed).then(||view!{row(class="mail-org-controls"){
                        text{{text("mail-work-seconds")}}
                        InputField(class="mail-work-number",label=text("mail-work-seconds"),value=Binding::controlled(Signal::derive_local(move||self.seconds.get()),move|v|self.seconds.set(v))) {}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{
                            if let Ok(v)=self.seconds.get_untracked().trim().parse::<u16>() && (1..=300).contains(&v){self.change(mail,Change::Seconds(v))}else{self.error.set(text("mail-work-delay-range"));}
                        }){{text("mail-work-apply")}}
                    }})}
                    {account.clone().map(|who|view!{column(class="mail-org-dialog-content"){text{{format!("{} · {who}",text("mail-work-notices"))}}row(class="mail-org-controls"){{notices()}}}})}
                }}
                {move||(!self.error.get().is_empty()).then(||view!{text(a11y:role=Role::Status){{move||self.error.get()}}})}
                row(class="mail-org-controls"){
                    {background()}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open.set(false)){{text("mail-folder-done")}}
                }
            }}},
        )
    }
}
fn option(
    key: &'static str,
    selected: impl Fn() -> bool + 'static,
    c: impl Fn() + 'static,
) -> AnyView {
    AnyView::new(
        view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,toggled=Signal::derive_local(selected),on:click=move |_|c()){{text(key)}}},
    )
}
fn adjust(
    key: &'static str,
    value: impl Fn() -> u16 + Copy + 'static,
    low: u16,
    high: u16,
    step: u16,
    unit: &'static str,
    change: impl Fn(u16) + Copy + 'static,
) -> AnyView {
    let title = text(key);
    let value = Signal::derive_local(value);
    let less = format!("{} · {title}", text("mail-work-less"));
    let more = format!("{} · {title}", text("mail-work-more"));
    AnyView::new(view! {row(class="mail-org-controls"){text{{title}}
       Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,a11y:label=less,disabled=Signal::derive_local(move||value.get()<=low),on:click=move |_|change(value.get_untracked().saturating_sub(step).max(low))){"−"}
       text{{move||format!("{}{unit}",value.get())}}
       Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,a11y:label=more,disabled=Signal::derive_local(move||value.get()>=high),on:click=move |_|change((value.get_untracked()+step).min(high))){"+"}
    }})
}
impl Mailbox {
    fn settings_key(self) -> String {
        self.account
            .with_value(|a| a.incoming_key())
            .unwrap_or_else(|_| "local-files".into())
    }
    pub(super) fn restore_order(self, folder: &str) {
        match prefs::order(&self.settings_key(), folder) {
            Ok(v) => self.listing.order.set(v),
            Err(e) => self.status.set(e.to_string()),
        }
    }
    pub(super) fn save_order(self) {
        if let Err(e) = prefs::set_order(
            &self.settings_key(),
            &self.active_folder.get_untracked(),
            self.listing.order.get_untracked(),
        ) {
            self.status.set(e.to_string());
        }
    }
}
