use gds::i18n::text_untracked as text;
use zgui::prelude::*;
pub(crate) fn copy(value: String, status: RwSignal<String>) {
    if let Some(clipboard) = try_use_clipboard() {
        clipboard.set_text(ClipboardKind::Standard, value);
        status.set(text("mail-copied"));
    } else {
        status.set(text("mail-clipboard-error"));
    }
}
