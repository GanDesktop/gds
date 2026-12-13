//! GDS Calendar — native Linux & Wayland calendar demo built on `zgui` and GDS Visual Language.

mod src {
    pub mod app;
    pub mod entities;
    pub mod features;
    pub mod pages;
    pub mod shared;
    pub mod widgets;
}

pub(crate) use src::{app, entities, features, pages, shared, widgets};

fn main() -> std::process::ExitCode {
    app::main()
}
