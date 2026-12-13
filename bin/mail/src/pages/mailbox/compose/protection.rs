use super::{recipients::Completion, *};
use crate::entities::protection::{Protection, Scheme};
use gds::ui::{
    IconName, IconProps, SegmentedControlProps, SegmentedOption, SegmentedSize, ToggleSwitchProps,
    ToggleSwitchSize,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::register_transient_overlay,
};
use zgui::{reactive::UnsyncCallback, view::Scoped};
use zgui_ui::{PopoverContentProps, overlay::OverlayState};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

const CHOICES: [(&str, Scheme, bool, bool); 7] = [
    ("mail-crypto-none", Scheme::OpenPgp, false, false),
    ("mail-crypto-p-sign", Scheme::OpenPgp, true, false),
    ("mail-crypto-p-encrypt", Scheme::OpenPgp, false, true),
    ("mail-crypto-p-both", Scheme::OpenPgp, true, true),
    ("mail-crypto-s-sign", Scheme::Smime, true, false),
    ("mail-crypto-s-encrypt", Scheme::Smime, false, true),
    ("mail-crypto-s-both", Scheme::Smime, true, true),
];

impl Draft {
    pub(super) fn protection_choice(self) -> &'static str {
        let p = self.form.protection.get();
        CHOICES
            .iter()
            .find(|(_, scheme, s, e)| (*scheme, *s, *e) == (p.scheme, p.sign, p.encrypt))
            .map_or(CHOICES[0].0, |choice| choice.0)
    }

    pub(super) fn protection_popover(self, mail: Mailbox, completion: Completion) -> AnyView {
        AnyView::new(Scoped::new(move || {
            let open = RwSignal::new_local(false);
            let anchor = NodeRef::new();

            let scheme_value =
                Signal::derive_local(move || match self.form.protection.get().scheme {
                    Scheme::OpenPgp => "openpgp".to_owned(),
                    Scheme::Smime => "smime".to_owned(),
                });
            let on_scheme_change = UnsyncCallback::new(move |next: String| {
                let scheme = if next == "smime" {
                    Scheme::Smime
                } else {
                    Scheme::OpenPgp
                };
                self.form.protection.update(|p| p.scheme = scheme);
                self.edited();
            });
            let sign_binding = Binding::controlled(
                Signal::derive_local(move || self.form.protection.get().sign),
                move |enabled: bool| {
                    self.form.protection.update(|p| p.sign = enabled);
                    self.edited();
                },
            );
            let encrypt_binding = Binding::controlled(
                Signal::derive_local(move || self.form.protection.get().encrypt),
                move |enabled: bool| {
                    self.form.protection.update(|p| p.encrypt = enabled);
                    self.edited();
                },
            );

            let trigger_icon = Signal::derive_local(move || {
                if self.form.protection.get().enabled() {
                    IconName::ShieldCheck
                } else {
                    IconName::Shield
                }
            });
            let trigger_active = Signal::derive_local(move || self.form.protection.get().enabled());
            let scheme_options = Signal::stored_local(vec![
                SegmentedOption::new("openpgp", "OpenPGP"),
                SegmentedOption::new("smime", "S/MIME"),
            ]);

            let overlay = OverlayState::new(Binding::TwoWay(open), false, None)
                .anchored_to(anchor)
                .provide();
            register_transient_overlay(overlay);

            view! {
                box(class = "mail-protection-anchor") {
                    Button(
                        node_ref = anchor,
                        class = "mail-protection-trigger",
                        variant = ButtonVariant::Outline,
                        active = trigger_active,
                        a11y:label = text("mail-crypto-title"),
                        a11y:has_popup = zgui::vocab::HasPopup::Dialog,
                        a11y:expanded = move || open.get(),
                        on:click = move |_| {
                            completion.close();
                            open.update(|v| *v = !*v);
                        },
                    ) {
                        Icon(name = trigger_icon, size = 16.0)
                        text {{move || {
                            let p = self.form.protection.get();
                            if p.enabled() {
                                text(self.protection_choice())
                            } else {
                                text("mail-crypto-title")
                            }
                        }}}
                    }
                    PopoverContent(
                        class = "mail-protection-popover",
                        placement = Placement::new(Side::Top, Align::Start),
                        offset = 6.0,
                    ) {
                        column(class = "mail-protection-sheet") {
                            text(class = "mail-protection-heading") {{text("mail-crypto-title")}}
                            SegmentedControl(
                                value = scheme_value,
                                on_change = on_scheme_change,
                                options = scheme_options,
                                size = SegmentedSize::Sm,
                                label = text("mail-crypto-protocol"),
                            )
                            row(class = "mail-protection-toggle-row") {
                                text(class = "mail-protection-toggle-label") {{text("mail-crypto-sign-toggle")}}
                                ToggleSwitch(
                                    checked = sign_binding,
                                    size = ToggleSwitchSize::Sm,
                                    label = text("mail-crypto-sign-toggle"),
                                )
                            }
                            row(class = "mail-protection-toggle-row") {
                                text(class = "mail-protection-toggle-label") {{text("mail-crypto-encrypt-toggle")}}
                                ToggleSwitch(
                                    checked = encrypt_binding,
                                    size = ToggleSwitchSize::Sm,
                                    label = text("mail-crypto-encrypt-toggle"),
                                )
                            }
                            {move || {
                                let p: Protection = self.form.protection.get();
                                p.enabled().then(|| view! {
                                    column(class = "mail-protection-notes") {
                                        text(class = "mail-compose-hint") {{text("mail-crypto-local-draft")}}
                                        text(class = "mail-compose-hint") {{text("mail-crypto-coverage")}}
                                    }
                                })
                            }}
                            box(class = "mail-protection-divider") {}
                            Button(
                                size = ButtonSize::Sm,
                                variant = ButtonVariant::Ghost,
                                on:click = move |_| {
                                    open.set(false);
                                    mail.workspace.show_security(
                                        mail,
                                        self.form.protection.get_untracked().scheme,
                                    );
                                },
                            ) {{text("mail-crypto-manage-keys")}}
                        }
                    }
                }
            }
        }))
    }
}
