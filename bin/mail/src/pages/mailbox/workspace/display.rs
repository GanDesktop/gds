//! Device-wide settings for the native window and its regional date display.
use super::{adjust, text};
use crate::features::workspace::display::{self, Display, Palette, Update};
use gds::{
    appearance::typography,
    i18n::Language,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
        field::InputFieldProps,
        time::Format,
    },
};
use zgui::prelude::*;
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy)]
pub(super) struct Panel {
    open: RwSignal<bool, LocalStorage>,
    zone: RwSignal<String, LocalStorage>,
    error: RwSignal<String, LocalStorage>,
}
impl Panel {
    pub fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            zone: RwSignal::new_local(String::new()),
            error: RwSignal::new_local(String::new()),
        }
    }
    pub fn show(self) {
        self.zone.set(
            display::current_untracked()
                .zone
                .map(|z| z.to_string())
                .unwrap_or_default(),
        );
        self.error.set(String::new());
        self.open.set(true);
    }
    pub fn visible(self) -> bool {
        self.open.get()
    }
    fn save(self, change: Update) {
        match display::update(change) {
            Ok(()) => self.error.set(String::new()),
            Err(e) => self.error.set(e.to_string()),
        }
    }
    fn set_zone(self) {
        let name = self.zone.get_untracked();
        let name = name.trim();
        if name.is_empty() {
            self.save(Update::Zone(None));
            return;
        }
        match name.parse::<chrono_tz::Tz>() {
            Ok(zone) => self.save(Update::Zone(Some(zone))),
            Err(_) => self.error.set(text("mail-display-zone-invalid")),
        }
    }
    pub fn view(self) -> AnyView {
        let lang = [
            (None, "mail-display-system"),
            (Some(Language::Chinese), "mail-display-chinese"),
            (Some(Language::English), "mail-display-english"),
        ];
        let region = [
            (None, "mail-display-follow-language"),
            (Some(Language::Chinese), "mail-display-region-cn"),
            (Some(Language::English), "mail-display-region-us"),
        ];
        let palette = [
            (Palette::System, "mail-display-system"),
            (Palette::Light, "mail-display-light"),
            (Palette::Dark, "mail-display-dark"),
            (Palette::Contrast, "mail-display-contrast"),
        ];
        let dates = [
            (Format::Relative, "mail-display-relative"),
            (Format::Absolute, "mail-display-absolute"),
        ];
        let zone = Binding::controlled(
            Signal::derive_local(move || self.zone.get()),
            move |value| self.zone.set(value),
        );
        AnyView::new(view! {ModalDialog(open=self.open,size=DialogSize::Lg) {
            column(class="mail-display-dialog"){
                DialogTitle{{text("mail-display-title")}}
                scroll(class="mail-display-scroll"){column(class="mail-display-sections"){
                    {self.choice("mail-display-language",lang,|d|d.language,Update::Language)}
                    {self.choice("mail-display-palette",palette,|d|d.palette,Update::Palette)}
                    {adjust("mail-display-font",||display::current().font_size,typography::MIN_SIZE as u16,typography::MAX_SIZE as u16,2," px",move|n|self.save(Update::Font(n)))}
                    {self.choice("mail-display-region",region,|d|d.region,Update::Region)}
                    {self.choice("mail-column-date",dates,|d|d.dates,Update::Dates)}
                    column(class="mail-display-zone"){
                        text{{text("mail-display-zone")}}
                        row(class="mail-display-zone-entry"){
                            InputField(class="mail-display-zone-input",label=text("mail-display-zone"),placeholder=text("mail-display-zone-example"),compact=true,value=zone){}
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.set_zone()){{text("mail-work-apply")}}
                        }
                    }
                    text(class="mail-display-sample",a11y:role=Role::Status){{move ||display::precise(std::time::SystemTime::now())}}
                    {move||(!self.error.get().is_empty()).then(||view!{text(a11y:role=Role::Alert){{move||self.error.get()}}})}
                }}
                row(class="mail-display-footer"){
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.open.set(false)){{text("mail-folder-done")}}
                }
            }
        }})
    }
    fn choice<T: Copy + PartialEq + 'static, const N: usize>(
        self,
        label: &'static str,
        options: [(T, &'static str); N],
        read: fn(Display) -> T,
        change: fn(T) -> Update,
    ) -> AnyView {
        let binding = Binding::controlled(
            Signal::derive_local(move || {
                let value = read(display::current());
                options
                    .iter()
                    .find(|(k, _)| *k == value)
                    .map(|(_, key)| key.to_string())
                    .unwrap_or_default()
            }),
            move |next: String| {
                if let Some((v, _)) = options.iter().find(|(_, key)| *key == next) {
                    self.save(change(*v));
                }
            },
        );
        AnyView::new(view! {row(class="mail-display-setting"){
            text(class="mail-display-label"){{text(label)}}
            Select(value=binding){
                SelectTrigger(class="mail-display-select",label=text(label)){SelectValue()}
                SelectContent{{options.into_iter().map(|(_,key)|{
                    let title=text(key);AnyView::new(view!{SelectItem(value=key,text=title.clone()){{title}}})
                }).collect::<Vec<_>>()}}
            }
        }})
    }
}
