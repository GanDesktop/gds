//! Layer 3 workspace navigation, enrichment, archive/remote loading, tab management, and Quick Access.

mod archive;
mod enrichment;
mod loader;
mod quick_access;
mod remote;
mod search;
mod tabs;
mod watchers;

pub(in crate::pages::workspace) use enrichment::EnrichmentRunner;
pub(in crate::pages::workspace) use quick_access::QuickAccess;
pub(in crate::pages::workspace) use tabs::Navigator;

#[cfg(test)]
mod tests;
