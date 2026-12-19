//! Shared dispatch for the toolbar, inspector, application menu and keyboard.
#[cfg(test)]
mod tests;

use super::*;
use crate::{
    entities::document::SpatialTransformOp as Op,
    features::{
        edit_canvas::{CancelOutcome, ReorderOp, ToolMode},
        navigation::{self, ZoomPreset},
    },
    shared::geometry::FitMode,
};
use gds::ui::IconName;
use zgui::{
    view::events,
    vocab::{Key, NamedKey},
};

macro_rules! commands {
    ($($name:ident => ($key:literal, $icon:ident)),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(super) enum Command {
            $($name),*
        }

        impl Command {
            const fn key(self) -> &'static str {
                match self {
                    $(Self::$name => $key),*
                }
            }

            pub(super) fn label(self) -> String {
                gds::i18n::text(self.key())
            }

            pub(super) fn label_untracked(self) -> String {
                gds::i18n::text_untracked(self.key())
            }

            pub(super) fn icon(self) -> IconName {
                match self {
                    $(Self::$name => IconName::$icon),*
                }
            }
        }
    };
}

commands! {
    Open => ("action-open", FileImage),
    OpenFolder => ("action-open-folder", FolderOpen),
    Paste => ("action-open-clipboard", Clipboard),
    Save => ("action-save", Save),
    SaveAs => ("action-save-as", Download),
    Copy => ("action-copy", Copy),
    Prev => ("action-prev", ChevronUp),
    Next => ("action-next", ChevronDown),
    Filmstrip => ("action-toggle-filmstrip", PanelLeft),
    Inspector => ("action-toggle-inspector", PanelRight),
    ZoomIn => ("action-zoom-in", ZoomIn),
    ZoomOut => ("action-zoom-out", ZoomOut),
    Fit => ("action-zoom-fit", Maximize),
    Actual => ("action-zoom-actual", ScanSearch),
    Width => ("action-zoom-fit-width", UnfoldHorizontal),
    Height => ("action-zoom-fit-height", UnfoldVertical),
    Cw => ("action-rotate-cw", RotateCw),
    Ccw => ("action-rotate-ccw", RotateCcw),
    FlipH => ("action-flip-h", FlipHorizontal2),
    FlipV => ("action-flip-v", FlipVertical2),
    Resize => ("action-resize", Scale),
    Undo => ("action-undo", Undo2),
    Redo => ("action-redo", Redo2),
    Crop => ("tool-apply-crop", Crop),
    Duplicate => ("action-duplicate", CopyPlus),
    Delete => ("action-delete-object", Trash),
    Forward => ("action-bring-forward", LayersArrowUp),
    Backward => ("action-send-backward", LayersArrowDown),
    Front => ("action-bring-to-front", LayersArrowUp),
    Back => ("action-send-to-back", LayersArrowDown),
    Rename => ("action-edit-location", Pencil),
    Trash => ("action-trash", Trash),
    Reveal => ("action-reveal", Folder),
    OpenWith => ("action-open-with", ExternalLink),
    Settings => ("action-settings", Settings),
    Help => ("action-help", BookOpen),
    Fullscreen => ("action-fullscreen", Maximize2),
    Logs => ("action-logs", List),
    About => ("action-about", Info),
    EditMetadata => ("inspector-edit-metadata", Pencil),
    Strip => ("inspector-strip-privacy", Shield),
    TogglePlay => ("action-play-pause", Play),
    PrevFrame => ("action-prev-frame", StepBack),
    NextFrame => ("action-next-frame", StepForward),
}

impl Command {
    pub(super) fn shortcut(self) -> Option<gds::ui::Shortcut> {
        use Command::*;
        gds::ui::Shortcut::parse(match self {
            Open => "Ctrl+O",
            OpenFolder => "Ctrl+Shift+O",
            Paste => "Ctrl+Shift+V",
            Save => "Ctrl+S",
            SaveAs => "Ctrl+Shift+S",
            Copy => "Ctrl+C",
            Prev => "Up",
            Next => "Down",
            Filmstrip => "Ctrl+B",
            Inspector => "Ctrl+P",
            ZoomIn => "+",
            ZoomOut => "-",
            Fit => "F",
            Actual => "Ctrl+1",
            Cw => "Ctrl+R",
            Ccw => "Ctrl+Shift+R",
            FlipH => "Ctrl+M",
            FlipV => "Ctrl+Shift+M",
            Undo => "Ctrl+Z",
            Redo => "Ctrl+Shift+Z",
            Crop => "Enter",
            Duplicate => "Ctrl+D",
            Delete => "Delete",
            Forward => "]",
            Backward => "[",
            Front => "Ctrl+]",
            Back => "Ctrl+[",
            Rename => "Ctrl+L",
            Trash => "Ctrl+Delete",
            Settings => "Ctrl+,",
            Help => "F1",
            Fullscreen => "F11",
            Logs => "Ctrl+Shift+L",
            EditMetadata => "Ctrl+I",
            TogglePlay => "Space",
            PrevFrame => ",",
            NextFrame => ".",
            Width | Height | Resize | Reveal | OpenWith | About | Strip => return None,
        })
    }
}

const fn tool_shortcut_key(mode: ToolMode) -> &'static str {
    match mode {
        ToolMode::Pointer => "V",
        ToolMode::Pan => "H",
        ToolMode::Eyedropper => "E",
        ToolMode::Crop => "C",
        ToolMode::Mosaic => "M",
        ToolMode::Blur => "B",
        ToolMode::Spotlight => "S",
        ToolMode::Arrow => "A",
        ToolMode::Rect => "R",
        ToolMode::Ellipse => "O",
        ToolMode::Line => "L",
        ToolMode::Brush => "P",
        ToolMode::Highlighter => "K",
        ToolMode::Text => "T",
        ToolMode::Number => "N",
    }
}

pub(super) fn tool_shortcut(mode: ToolMode) -> Option<gds::ui::Shortcut> {
    gds::ui::Shortcut::parse(tool_shortcut_key(mode))
}

fn tool_for_key(letter: &str) -> Option<ToolMode> {
    use strum::IntoEnumIterator as _;
    ToolMode::iter().find(|&tool| tool_shortcut_key(tool).eq_ignore_ascii_case(letter))
}

const fn navigation_command_for_arrow(key: NamedKey) -> Option<Command> {
    match key {
        NamedKey::ArrowUp | NamedKey::ArrowLeft => Some(Command::Prev),
        NamedKey::ArrowDown | NamedKey::ArrowRight => Some(Command::Next),
        _ => None,
    }
}

fn is_node_focused(node: NodeRef) -> bool {
    zgui::view::focused_node()
        .get_untracked()
        .is_some_and(|focused| node.get_untracked() == Some(focused) || node.contains(focused))
}

impl Page {
    pub(super) fn enabled(self, c: Command) -> bool {
        use Command::*;
        let w = self.window();
        if w.busy.get_untracked() {
            return false;
        }
        self.read(|s| {
            let can_edit = s.doc.as_ref().is_some_and(DocumentState::supports_editing);
            match c {
                Open | OpenFolder | Paste | Settings | Help | Fullscreen | About => true,
                Filmstrip => {
                    w.subpage.get_untracked().is_settings()
                        || (!w.subpage.get_untracked().is_open()
                            && s.doc
                                .as_ref()
                                .is_some_and(|d| d.decoded.origin.path().is_some()))
                }
                Inspector => !w.subpage.get_untracked().is_open() && s.doc.is_some(),
                Logs => gds::ui::logs::is_enabled(),
                Prev => s.catalog.can_step_prev(),
                Next => s.catalog.can_step_next(),
                _ if self.is_loading_untracked() || s.doc.is_none() => false,
                Undo => can_edit && s.history.can_undo(),
                Redo => can_edit && s.history.can_redo(),
                Crop => can_edit && s.tool.staged_crop.is_some(),
                Delete => {
                    can_edit && (!s.tool.selection.is_empty() || s.tool.staged_crop.is_some())
                }
                Duplicate | Forward | Backward | Front | Back => {
                    can_edit && !s.tool.selection.is_empty()
                }
                Cw | Ccw | FlipH | FlipV | Resize => can_edit,
                Reveal | Rename | Trash | OpenWith => s
                    .doc
                    .as_ref()
                    .is_some_and(|d| d.decoded.origin.path().is_some()),
                TogglePlay | PrevFrame | NextFrame => {
                    !w.subpage.get_untracked().is_open()
                        && s.doc.as_ref().is_some_and(DocumentState::is_animated)
                }
                Save | SaveAs | Copy | ZoomIn | ZoomOut | Fit | Actual | Width | Height
                | EditMetadata | Strip => true,
            }
        })
    }

    pub(super) fn tool_enabled(self, tool: ToolMode) -> bool {
        if !self.enabled(Command::Copy) {
            return false;
        }
        if !tool.requires_editing() {
            return true;
        }
        self.read(|s| s.doc.as_ref().is_some_and(DocumentState::supports_editing))
    }

    fn edit_document(self, f: impl FnOnce(&mut DocumentState, &mut ToolFsm, &mut EditHistory)) {
        self.flush_text();
        self.cancel_gesture();
        let edited = self.change(|s| {
            let Some(doc) = s.doc.as_mut() else {
                return false;
            };
            if !doc.supports_editing() {
                return false;
            }
            f(doc, &mut s.tool, &mut s.history);
            true
        });
        if edited {
            self.fit();
            self.changed();
            self.render();
        }
    }

    fn apply_zoom_fit(self, mode: FitMode) {
        let vp = self.window().size.get();
        let changed = self.change(|s| {
            let Some(doc) = s.doc.as_ref() else {
                return false;
            };
            let (width, height) = doc.output_dimensions();
            s.transform =
                ViewportTransform::compute_fit(mode, vp, Size2::new(width as f32, height as f32));
            true
        });
        if changed {
            self.zoom_changed();
        }
    }

    fn apply_zoom_preset(self, preset: ZoomPreset) {
        let vp = self.window().size.get();
        let changed = self.change(|s| {
            let Some(doc) = s.doc.as_ref() else {
                return false;
            };
            let (width, height) = doc.output_dimensions();
            navigation::apply_zoom_preset(
                preset,
                &mut s.transform,
                vp,
                Size2::new(width as f32, height as f32),
            );
            true
        });
        if changed {
            self.zoom_changed();
        }
    }

    pub(super) fn action(self, c: Command) {
        let _ = self.try_action(c);
    }

    fn try_action(self, c: Command) -> bool {
        use Command::*;
        if !self.enabled(c) {
            return false;
        }
        let w = self.window();
        match c {
            Open | OpenFolder => self.pick(c),
            SaveAs => self.open_export_dialog(false),
            Paste => self.open_clipboard(),
            Save => self.save(),
            Copy => self.copy(),
            Settings => {
                self.pause_playback();
                self.dismiss_popovers();
                self.flush_text();
                self.close_rename();
                w.subpage.update(|v| {
                    *v = if *v == Subpage::Settings {
                        Subpage::None
                    } else {
                        Subpage::Settings
                    };
                });
            }
            Help => {
                self.pause_playback();
                self.dismiss_popovers();
                self.flush_text();
                self.close_rename();
                w.subpage.update(|v| {
                    *v = if *v == Subpage::Help {
                        Subpage::None
                    } else {
                        Subpage::Help
                    };
                });
            }
            Fullscreen => {
                self.dismiss_popovers();
                self.toggle_fullscreen();
            }
            Logs => {
                self.dismiss_popovers();
                gds::ui::logs::open();
            }
            About => {
                self.pause_playback();
                self.dismiss_popovers();
                w.about.set(true);
            }
            Filmstrip => {
                if let Err(e) = w.prefs.edit(|p| p.filmstrip_open = !p.filmstrip_open) {
                    self.error(e);
                }
            }
            Inspector => {
                if let Err(e) = w.prefs.edit(|p| p.inspector_open = !p.inspector_open) {
                    self.error(e);
                }
            }
            Prev => {
                if let Some(path) = self.read(|s| s.catalog.peek_prev()) {
                    self.open_path(path);
                }
            }
            Next => {
                if let Some(path) = self.read(|s| s.catalog.peek_next()) {
                    self.open_path(path);
                }
            }
            Rename => {
                self.flush_text();
                let initial = self.read(|s| {
                    s.doc
                        .as_ref()
                        .map(|d| d.decoded.origin.display_name())
                        .unwrap_or_default()
                });
                self.open_rename(initial);
            }
            Trash => {
                if let Some(path) = self.path() {
                    self.request(Pending::Trash(path));
                }
            }
            Reveal => self.reveal_in_files(),
            OpenWith => self.open_with_chooser(),
            EditMetadata => self.open_metadata_dialog(),
            Strip => self.strip(),
            Width => self.apply_zoom_fit(FitMode::FillWidth),
            Height => self.apply_zoom_fit(FitMode::FillHeight),
            ZoomIn => self.apply_zoom_preset(ZoomPreset::ZoomIn),
            ZoomOut => self.apply_zoom_preset(ZoomPreset::ZoomOut),
            Fit => self.apply_zoom_preset(ZoomPreset::Fit),
            Actual => self.apply_zoom_preset(ZoomPreset::Actual),
            Undo => self.edit_document(|doc, tool, hist| {
                hist.undo(doc);
                tool.staged_crop = None;
                tool.selection.reconcile(&doc.annotations);
            }),
            Redo => self.edit_document(|doc, tool, hist| {
                hist.redo(doc);
                tool.staged_crop = None;
                tool.selection.reconcile(&doc.annotations);
            }),
            Crop => self.edit_document(|doc, tool, hist| {
                tool.apply_staged_crop(doc, hist);
            }),
            Delete => self.edit_document(|doc, tool, hist| {
                tool.delete_selected_or_crop(doc, hist);
            }),
            Duplicate => self.edit_document(|doc, tool, hist| {
                tool.duplicate_selected(doc, hist);
            }),
            Cw => self.edit_document(|doc, tool, hist| {
                tool.apply_spatial_transform(Op::RotateCw, doc, hist);
            }),
            Ccw => self.edit_document(|doc, tool, hist| {
                tool.apply_spatial_transform(Op::RotateCcw, doc, hist);
            }),
            FlipH => self.edit_document(|doc, tool, hist| {
                tool.apply_spatial_transform(Op::FlipHorizontal, doc, hist);
            }),
            FlipV => self.edit_document(|doc, tool, hist| {
                tool.apply_spatial_transform(Op::FlipVertical, doc, hist);
            }),
            Resize => self.open_resize_dialog(),
            Forward => self.edit_document(|doc, tool, hist| {
                tool.reorder_selection(ReorderOp::BringForward, doc, hist);
            }),
            Backward => self.edit_document(|doc, tool, hist| {
                tool.reorder_selection(ReorderOp::SendBackward, doc, hist);
            }),
            Front => self.edit_document(|doc, tool, hist| {
                tool.reorder_selection(ReorderOp::BringToFront, doc, hist);
            }),
            Back => self.edit_document(|doc, tool, hist| {
                tool.reorder_selection(ReorderOp::SendToBack, doc, hist);
            }),
            TogglePlay => self.toggle_playback(),
            PrevFrame => self.step_frame(-1),
            NextFrame => self.step_frame(1),
        }
        true
    }

    pub(super) fn zoom_changed(self) {
        self.repaint();
        if self.read(|s| {
            s.doc
                .as_ref()
                .is_some_and(|d| d.format() == gds::service::image::source::Format::Svg)
        }) {
            self.render();
        }
    }

    pub(super) fn select_tool(self, t: ToolMode) {
        if !self.tool_enabled(t) {
            return;
        }
        self.flush_text();
        self.cancel_gesture();
        self.change(|s| {
            s.tool.set_tool(t, &mut s.history);
        });
        self.changed();
        self.repaint();
        self.focus();
    }

    pub(super) fn cancel_gesture(self) {
        let (needs_render, needs_repaint) = self.change(|s| {
            let had_pan = s.pan.take().is_some();
            if !s.tool.is_pointer_gesture() {
                return (false, had_pan);
            }
            let had_preview = s.preview_objects.is_some();
            let cancel = s.tool.cancel_pointer_gesture(&mut s.history);
            s.gesture += 1;
            (
                cancel == CancelOutcome::NeedsRestoreComplete || had_preview,
                true,
            )
        });
        if needs_render {
            self.render();
        }
        if needs_repaint {
            self.repaint();
        }
    }

    pub(super) fn escape(self) {
        let w = self.window();
        if w.active_popover.get_untracked() != ActivePopover::None {
            self.dismiss_popovers();
        } else if self.is_renaming() {
            self.close_rename();
        } else if w.subpage.get_untracked().is_open() {
            w.subpage.set(Subpage::None);
        } else {
            let (needs_render, changed) = self.change(|s| {
                let had_pan = s.pan.take().is_some();
                let had_preview = s.preview_objects.is_some();
                let cancel = s.tool.cancel_active(&mut s.history);
                let default_tool = s.doc.as_ref().map_or(ToolMode::Pointer, |doc| {
                    if doc.supports_editing() {
                        ToolMode::Pointer
                    } else {
                        ToolMode::Pan
                    }
                });
                let changed_selection_or_tool = if cancel == CancelOutcome::None {
                    if s.tool.selection.clear() {
                        s.history.break_coalesce();
                        true
                    } else if s.tool.tool != default_tool {
                        s.tool.set_tool(default_tool, &mut s.history);
                        true
                    } else {
                        false
                    }
                } else {
                    true
                };
                if cancel != CancelOutcome::None || had_pan {
                    s.gesture += 1;
                }
                let needs_render = cancel == CancelOutcome::NeedsRestoreComplete || had_preview;
                let changed = needs_render || changed_selection_or_tool || had_pan;
                (needs_render, changed)
            });
            let closed_text = self.text_editor_node().is_some();
            self.close_text_editor();
            if changed || closed_text {
                self.changed();
                if needs_render {
                    self.render();
                }
                self.repaint();
            } else {
                let _ = self.exit_fullscreen();
            }
        }
        self.focus();
    }

    pub(super) fn key(self, ev: &mut EventCx<'_, events::KeyDown>) {
        use Command::*;
        use NamedKey as K;
        let w = self.window();
        if w.confirm.is_open_untracked()
            || w.resize_dialog.is_open_untracked()
            || w.export_dialog.is_open_untracked()
            || w.metadata_dialog.is_open_untracked()
            || w.about.get_untracked()
            || w.busy.get_untracked()
            || gds::ui::keytips::has_active_modal_scope()
        {
            return;
        }
        let ctrl = ev.modifiers.primary();
        let shift = ev.modifiers.shift();
        let alt = ev.modifiers.alt();
        let entry = zgui::view::focus_is_text_entry();
        let letter = if let Key::Character(c) = &ev.key {
            c.to_lowercase()
        } else {
            String::new()
        };
        if ev.key == Key::Named(K::Escape) && !ctrl && !alt {
            self.escape();
        } else if ev.key == Key::Named(K::F11) && !ctrl && !shift && !alt {
            if !self.try_action(Fullscreen) {
                return;
            }
        } else if ev.key == Key::Named(K::F1) && !ctrl && !shift && !alt {
            if !self.try_action(Help) {
                return;
            }
        } else if ctrl && shift && !alt && letter == "l" && !entry && gds::ui::logs::is_enabled() {
            if !self.try_action(Logs) {
                return;
            }
        } else if ctrl && !shift && !alt && letter == "q" {
            self.request(Pending::Quit);
        } else if ctrl && !shift && !alt && letter == "," {
            if !self.try_action(Settings) {
                return;
            }
        } else if w.subpage.get_untracked().is_open() {
            if w.subpage.get_untracked().is_settings() && ctrl && !shift && !alt && letter == "b" {
                if !self.try_action(Filmstrip) {
                    return;
                }
            } else if alt && !ctrl && !shift && ev.key == Key::Named(K::ArrowLeft) {
                self.escape();
            } else {
                return;
            }
        } else if !ctrl
            && !alt
            && ev.key == Key::Named(K::Enter)
            && let Some((value, node)) = self.rename_editor()
            && is_node_focused(node)
        {
            self.rename(value.get_untracked());
        } else if !ctrl
            && !alt
            && !shift
            && ev.key == Key::Named(K::Enter)
            && let Some(node) = self.text_editor_node()
            && is_node_focused(node)
        {
            self.flush_text();
            self.focus();
        } else if alt || (entry && !(ctrl && !shift && letter == "s")) {
            return;
        } else if let Some(cmd) = match (ctrl, shift, letter.as_str()) {
            (true, true, "v") => Some(Paste),
            (true, true, "s") => Some(SaveAs),
            (true, true, "z") => Some(Redo),
            (true, true, "o") => Some(OpenFolder),
            (true, true, "r") => Some(Ccw),
            (true, true, "m") => Some(FlipV),
            (true, false, "s") => Some(Save),
            (true, false, "c") => Some(Copy),
            (true, false, "o") => Some(Open),
            (true, false, "z") => Some(Undo),
            (true, false, "y") => Some(Redo),
            (true, false, "b") => Some(Filmstrip),
            (true, false, "p") => Some(Inspector),
            (true, false, "i") => Some(EditMetadata),
            (true, false, "l") => Some(Rename),
            (true, false, "d") => Some(Duplicate),
            (true, false, "r") => Some(Cw),
            (true, false, "m") => Some(FlipH),
            (true, _, "]") | (_, true, "}") => Some(Front),
            (true, _, "[") | (_, true, "{") => Some(Back),
            (false, false, "]") => Some(Forward),
            (false, false, "[") => Some(Backward),
            (_, _, "+" | "=") => Some(ZoomIn),
            (_, _, "-") => Some(ZoomOut),
            (false, false, " ") => Some(TogglePlay),
            (false, false, ",") => Some(PrevFrame),
            (false, false, ".") => Some(NextFrame),
            (true, false, "0") | (false, false, "f") => Some(Fit),
            (true, false, "1") => Some(Actual),
            _ => None,
        } {
            if !self.try_action(cmd) {
                return;
            }
        } else if ctrl && !shift && letter == "a" {
            if !self.enabled(Copy)
                || !self.read(|s| s.doc.as_ref().is_some_and(DocumentState::supports_editing))
            {
                return;
            }
            self.flush_text();
            self.cancel_gesture();
            self.change(|s| {
                if let Some(doc) = &s.doc {
                    s.tool.select_all(doc, &mut s.history);
                }
            });
            self.changed();
            self.repaint();
        } else if !ctrl
            && !shift
            && let Some(t) = tool_for_key(letter.as_str())
        {
            if !self.tool_enabled(t) {
                return;
            }
            self.select_tool(t);
        } else {
            match ev.key {
                Key::Named(K::Delete) if ctrl && !shift => {
                    if !self.try_action(Trash) {
                        return;
                    }
                }
                Key::Named(K::Delete | K::Backspace) if !ctrl && !shift => {
                    if !self.try_action(Delete) {
                        return;
                    }
                }
                Key::Named(K::Space) if !ctrl && !shift => {
                    if !self.try_action(TogglePlay) {
                        return;
                    }
                }
                Key::Named(K::Enter) if !ctrl && !shift => {
                    let on_canvas = zgui::view::focused_node().get_untracked().is_none()
                        || is_node_focused(w.viewport);
                    if !on_canvas || !self.try_action(Crop) {
                        return;
                    }
                }
                Key::Named(K::Home | K::End) if !ctrl && !shift => {
                    let Some(path) = self.read(|s| {
                        if ev.key == Key::Named(K::Home) {
                            s.catalog.first()
                        } else {
                            s.catalog.last()
                        }
                    }) else {
                        return;
                    };
                    self.open_path(path);
                }
                Key::Named(k @ (K::ArrowUp | K::ArrowLeft | K::ArrowRight | K::ArrowDown))
                    if !ctrl =>
                {
                    if self.read(|s| s.tool.selection.is_empty()) {
                        if shift {
                            return;
                        }
                        let Some(cmd) = navigation_command_for_arrow(k) else {
                            return;
                        };
                        if !self.try_action(cmd) {
                            return;
                        }
                    } else {
                        if !self.enabled(Copy) {
                            return;
                        }
                        let step = if shift { 10. } else { 1. };
                        let (dx, dy) = match k {
                            K::ArrowUp => (0., -step),
                            K::ArrowLeft => (-step, 0.),
                            K::ArrowRight => (step, 0.),
                            _ => (0., step),
                        };
                        let nudged = self.change(|s| {
                            s.doc.as_mut().is_some_and(|doc| {
                                s.tool.nudge_selection(dx, dy, doc, &mut s.history)
                            })
                        });
                        if !nudged {
                            return;
                        }
                        self.changed();
                        self.render();
                    }
                }
                _ => return,
            }
        }
        ev.prevent_default();
        ev.stop_propagation();
    }
}
