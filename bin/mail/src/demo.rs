//! Compatibility entry point with example messages on an unconfigured account.
mod app;
mod entities;
mod features;
mod pages;
mod shared;
mod widgets;

fn main() -> anyhow::Result<()> {
    app::run(&[
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/mail-reader/presentation/newsletter.eml"
        )),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/mail-reader/assets/invoice.eml"
        )),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/mail-reader/assets/ticket.eml"
        )),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/mail-reader/assets/review.eml"
        )),
    ])
}
