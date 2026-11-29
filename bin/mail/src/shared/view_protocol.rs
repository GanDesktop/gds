//! Private stdin/stdout protocol between the inbox and its offscreen Servo WebView.
use serde::{Deserialize, Serialize};

fn default_zoom() -> u16 {
    100
}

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
        #[serde(default = "default_zoom")]
        zoom: u16,
    },
    Input(Input),
    Close,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Input {
    Resize {
        width: u32,
        height: u32,
        scale: f32,
        #[serde(default = "default_zoom")]
        zoom: u16,
    },
    Pointer {
        action: Pointer,
        x: f32,
        y: f32,
    },
    Scroll {
        dx: f32,
        dy: f32,
        x: f32,
        y: f32,
    },
    Key {
        key: String,
        shift: bool,
    },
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

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Deserialize)]
    enum LegacyCommand {
        Open { width: u32 },
        Input(LegacyInput),
    }
    #[derive(Deserialize)]
    enum LegacyInput {
        Resize { width: u32 },
    }

    #[test]
    fn zoom_is_optional_for_old_hosts_and_ignored_by_old_renderers() {
        let open =
            r#"{"page":5,"event":{"Open":{"path":"/mail","width":320,"height":180,"scale":1}}}"#;
        let resize =
            r#"{"page":5,"event":{"Input":{"Resize":{"width":360,"height":180,"scale":1}}}}"#;
        for old in [open, resize] {
            let mut packet: PageEvent<Command> = serde_json::from_str(old).unwrap();
            let (width, zoom) = match &mut packet.event {
                Command::Open { width, zoom, .. }
                | Command::Input(Input::Resize { width, zoom, .. }) => (*width, zoom),
                _ => panic!("unexpected packet"),
            };
            assert_eq!(*zoom, 100);
            *zoom = 125;
            let current = serde_json::to_string(&packet).unwrap();
            let prior: PageEvent<LegacyCommand> = serde_json::from_str(&current).unwrap();
            assert_eq!(prior.page, 5);
            let (LegacyCommand::Open { width: old_width }
            | LegacyCommand::Input(LegacyInput::Resize { width: old_width })) = prior.event;
            assert_eq!(old_width, width);
        }
    }
}
