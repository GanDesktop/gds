//! Install Mail styles on each native window host.
pub(super) fn install() {
    zgui::view::install_stylesheet(
        "gds-mail",
        zgui::include_css!(
            "document.css",
            "document/receipts.css",
            "document/calendar.css",
            "compose.css",
            "chrome.css",
            "inbox.css",
            "search.css",
            "conversations.css",
            "accounts.css",
            "contacts.css",
            "migration.css",
            "archive.css",
            "organize.css",
            "workspace/settings.css",
        ),
    );
}
