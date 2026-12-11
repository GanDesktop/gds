use super::*;
use crate::entities::outbox::schedule::{Choice, Plan, local_zone};
use chrono::{Duration, Local, Utc};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::InputFieldProps,
};
use zgui::reactive::on_cleanup_local;

impl Draft {
    pub(super) fn timing(self, mail: Mailbox) -> AnyView {
        let raw = RwSignal::new_local(
            (Local::now() + Duration::hours(1))
                .format("%Y-%m-%d %H:%M")
                .to_string(),
        );
        let zone = local_zone();
        let value =
            Binding::controlled(Signal::derive_local(move || raw.get()), move |s| raw.set(s));
        AnyView::new(view! {column(class="mail-schedule-panel"){
            text(class="mail-compose-body-label") {{gds::t!("mail-schedule-zone",zone=zone)}}
            InputField(value=value, label=text("mail-schedule-when"), placeholder="YYYY-MM-DD HH:MM") {}
            text(class="mail-status") {{text("mail-schedule-policy")}}
            row(class="mail-schedule-actions"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.choose_time(mail,Choice::Undo)) {{text("mail-schedule-grace")}}
                {move || self.time_choices(mail, &raw.get())}
            }
        }})
    }
    fn time_choices(self, mail: Mailbox, raw: &str) -> Vec<AnyView> {
        let options = match Plan::local_options(raw) {
            Ok(options) if options.iter().any(|p| p.future().is_ok()) => options,
            result => {
                let key = if result.is_ok() {
                    "mail-schedule-past"
                } else {
                    "mail-schedule-invalid"
                };
                return vec![AnyView::new(
                    view! { text(a11y:role=Role::Alert) {{text(key)}} },
                )];
            }
        };
        let ambiguous = options.len() > 1;
        options
            .into_iter()
            .map(|plan| {
                let label = if ambiguous {
                    gds::t!("mail-schedule-fold", time = plan.wall.clone())
                } else {
                    text("mail-schedule-confirm")
                };
                let expired = plan.future().is_err();
                AnyView::new(view! {
                    Button(size=ButtonSize::Sm, disabled=expired,
                        on:click=move |_|self.choose_time(mail,Choice::At(plan.clone()))) {{label}}
                })
            })
            .collect()
    }
    fn choose_time(self, mail: Mailbox, choice: Choice) {
        self.delivery_choice.set_value(choice);
        self.scheduling.set(false);
        self.send_choice(mail, false);
    }
}
impl outbox::QueueView {
    pub(in crate::pages::mailbox) fn start_clock(self, mail: Mailbox) {
        let working = RwSignal::new(false);
        let tick = move || {
            let now = Utc::now().timestamp();
            if mail.offline.get_untracked()
                || working.get_untracked()
                || now < self.wake.get_untracked()
            {
                return;
            }
            working.set(true);
            self.wake.set(i64::MAX);
            mail.tasks.run_blocking(
                "Deliver due scheduled mail",
                transport::service_schedules,
                move |result| {
                    if working.try_get_untracked().is_none() {
                        return;
                    }
                    working.set(false);
                    match result {
                        Ok((next, changed)) => {
                            self.wake.update(|wake| *wake = (*wake).min(next));
                            if mail.account.with_value(|account| {
                                account.sender_key().is_ok_and(|key| changed.contains(&key))
                            }) {
                                self.refresh(mail);
                            }
                        }
                        Err(error) => {
                            self.wake
                                .update(|wake| *wake = (*wake).min(Utc::now().timestamp() + 30));
                            mail.status.set(error.to_string());
                        }
                    }
                },
            );
        };
        let clock = zgui::view::time::set_interval(std::time::Duration::from_secs(1), tick);
        on_cleanup_local(move || drop(clock));
    }
}
