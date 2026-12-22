//! GDS Calendar — native Linux & Wayland calendar built on `zgui` and GDS Visual Language.

mod app;
mod entities;
mod features;
mod pages;
mod shared;
mod widgets;

fn main() -> std::process::ExitCode {
    app::main()
}
