//! Private stdin/stdout protocol between the inbox and its offscreen Servo WebView.
use serde::{Deserialize, Serialize};

pub const LINK_BASE: &str = "https://gds-mail-link.invalid/";

#[derive(Debug, Serialize, Deserialize)]
pub struct PageEvent<T> {
    pub page: u64,
    pub event: T,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Command {
    Open {
        path: std::path::PathBuf,
        width: u32,
        height: u32,
        scale: f32,
    },
    Input(Input),
    Close,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Input {
    Resize { width: u32, height: u32, scale: f32 },
    Pointer { action: Pointer, x: f32, y: f32 },
    Scroll { dx: f32, dy: f32, x: f32, y: f32 },
    Key { key: String, shift: bool },
    Copy,
    SelectAll,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Pointer {
    Down,
    Move,
    Up,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Output {
    /// Exactly this many PNG bytes follow the newline.
    Frame {
        length: usize,
    },
    Link {
        index: usize,
    },
    Selection {
        text: String,
    },
    TabLinks {
        next: bool,
        previous: bool,
    },
    Cursor {
        pointer: bool,
        text: bool,
    },
}
