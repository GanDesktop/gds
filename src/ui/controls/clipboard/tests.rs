use std::rc::Rc;

use zgui::prelude::Get;
use zgui::reactive::{Mounted, RwSignal, Signal, UnsyncCallback};
use zgui::view;

use super::CopyButtonProps;

#[test]
fn copy_button_mounts_in_icon_and_labeled_modes_without_window_host() {
    zgui::reactive::install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let value = Signal::stored_local("https://example.invalid/cal.ics".to_owned());
        let seen = Rc::new(std::cell::RefCell::new(None::<String>));
        let seen_cb = Rc::clone(&seen);
        let _icon_view = view! {
            CopyButton(
                value = value,
                on_copied = UnsyncCallback::new(move |copied: String| {
                    *seen_cb.borrow_mut() = Some(copied);
                }),
            )
        };
        let label = RwSignal::new_local("Copy URL".to_owned());
        let _btn_view = view! {
            CopyButton(
                value = value,
                label = Signal::derive_local(move || label.get()),
            )
        };
        assert!(seen.borrow().is_none());
    });
    scope.unmount();
}
