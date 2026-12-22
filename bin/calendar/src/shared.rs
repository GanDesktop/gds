//! Shared utilities: date/time formatting, semantic calendar palette, i18n catalog, and base CSS.
//!
//! Strictly free of `entities` imports (FSD bottom layer).

pub mod i18n;
pub mod palette;
pub mod styles;
pub mod time;

#[allow(unused_imports)]
pub use i18n::{Catalog, catalog};
#[allow(unused_imports)]
pub use time::parse_date_input;
