//! Native GDS Mail client.
mod app;
mod entities;
mod features;
mod pages;
mod shared;
mod widgets;

fn main() -> anyhow::Result<()> {
    app::run(&[])
}
