use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use zgui::app::Fonts;
use zgui::geom::{CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Mounted, RwSignal, UnsyncCallback, install};
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Timestamp,
};
use zgui_platform_headless::{Harness, OffscreenSurface};

use super::{
    ScrollRequest, SearchCatalogue, SearchChoiceFieldProps, SearchOption,
    default_search_empty_text, target_scroll_offset,
};
use crate::{
    app::{Gds, test_support::noop_renderer},
    i18n::Language,
    service::task_manager::Scope,
};

fn build_600_font_options() -> Vec<SearchOption> {
    let mut items = Vec::with_capacity(600);
    items.push(SearchOption::new("__system__", "System default").with_keywords(["auto"]));
    items.extend(
        (0..199).map(|i| {
            SearchOption::new(format!("font-alpha-{i:03}"), format!("Adwaita Sans {i:03}"))
        }),
    );
    items.extend(
        (0..150)
            .map(|i| SearchOption::new(format!("font-noto-{i:03}"), format!("Noto Sans {i:03}"))),
    );
    items.extend((0..79).map(|i| {
        SearchOption::new(
            format!("font-sarasa-{i:03}"),
            format!("Sarasa Gothic {i:03}"),
        )
    }));
    items.push(SearchOption::new("Sarasa UI SC", "Sarasa UI SC").with_keywords(["cjk", "chinese"]));
    items.extend((0..40).map(|i| {
        SearchOption::new(
            format!("font-source-{i:03}"),
            format!("Source Code Pro {i:03}"),
        )
    }));
    items.extend(
        (0..130).map(|i| SearchOption::new(format!("font-zed-{i:03}"), format!("Zed Mono {i:03}"))),
    );
    assert_eq!(items.len(), 600);
    items
}

struct NodeSnap {
    role: String,
    label: Option<String>,
    value: Option<String>,
    is_expanded: Option<bool>,
    is_selected: Option<bool>,
    active_descendant: Option<String>,
    bounds: Option<(f64, f64, f64, f64)>,
    translate: (f64, f64),
    children: Vec<String>,
}

struct A11yTreeState {
    nodes: HashMap<String, NodeSnap>,
    root: Option<String>,
}

impl A11yTreeState {
    fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            root: None,
        }
    }

    fn sync(&mut self, offscreen: &OffscreenSurface) {
        for update in offscreen.take_a11y_log() {
            if let Some(tree) = update.tree {
                self.root = Some(format!("{:?}", tree.root));
            }
            for (id, node) in update.nodes {
                let translate = match node.transform() {
                    Some(affine) => {
                        let c = affine.as_coeffs();
                        (c[4], c[5])
                    }
                    None => (0.0, 0.0),
                };
                let bounds = node.bounds().map(|b| (b.x0, b.y0, b.x1, b.y1));
                let snap = NodeSnap {
                    role: format!("{:?}", node.role()),
                    label: node.label().map(str::to_owned),
                    value: node.value().map(str::to_owned),
                    is_expanded: node.is_expanded(),
                    is_selected: node.is_selected(),
                    active_descendant: node.active_descendant().map(|t| format!("{t:?}")),
                    bounds,
                    translate,
                    children: node
                        .children()
                        .iter()
                        .map(|child| format!("{child:?}"))
                        .collect(),
                };
                self.nodes.insert(format!("{id:?}"), snap);
            }
        }
    }

    fn live_ids(&self) -> HashSet<String> {
        let mut visited = HashSet::new();
        let Some(root_id) = &self.root else {
            return visited;
        };
        let mut stack = vec![root_id.clone()];
        while let Some(id) = stack.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            if let Some(node) = self.nodes.get(&id) {
                for child in &node.children {
                    stack.push(child.clone());
                }
            }
        }
        visited
    }

    fn window_rects(&self) -> HashMap<String, (f32, f32, f32, f32)> {
        let mut rects = HashMap::new();
        let Some(root_id) = &self.root else {
            return rects;
        };
        let Some(root_node) = self.nodes.get(root_id) else {
            return rects;
        };
        let mut stack: Vec<_> = root_node
            .children
            .iter()
            .map(|child| (child.clone(), (0.0_f64, 0.0_f64)))
            .collect();
        while let Some((id, (ox, oy))) = stack.pop() {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            let (nx, ny) = (ox + node.translate.0, oy + node.translate.1);
            if let Some((x0, y0, x1, y1)) = node.bounds {
                rects.insert(
                    id,
                    (
                        (nx + x0) as f32,
                        (ny + y0) as f32,
                        (nx + x1) as f32,
                        (ny + y1) as f32,
                    ),
                );
            }
            for child in &node.children {
                stack.push((child.clone(), (nx, ny)));
            }
        }
        rects
    }

    fn combobox(&self) -> (String, &NodeSnap) {
        let live = self.live_ids();
        self.nodes
            .iter()
            .find(|(id, node)| live.contains(*id) && node.role == "ComboBox")
            .map(|(id, node)| (id.clone(), node))
            .expect("live Role::ComboBox node")
    }

    fn live_role_count(&self, role_name: &str) -> usize {
        let live = self.live_ids();
        self.nodes
            .iter()
            .filter(|(id, node)| live.contains(*id) && node.role == role_name)
            .count()
    }

    fn active_option_label(&self) -> Option<&str> {
        let (_, combo) = self.combobox();
        let active_id = combo.active_descendant.as_ref()?;
        let live = self.live_ids();
        if !live.contains(active_id) {
            return None;
        }
        self.nodes.get(active_id)?.label.as_deref()
    }

    fn option_is_selected(&self, label: &str) -> Option<bool> {
        let live = self.live_ids();
        self.nodes
            .iter()
            .find(|(id, node)| {
                live.contains(*id)
                    && node.role == "ListBoxOption"
                    && node.label.as_deref() == Some(label)
            })
            .and_then(|(_, node)| node.is_selected)
    }

    fn option_rect(&self, label: &str) -> Option<(f32, f32, f32, f32)> {
        let live = self.live_ids();
        let rects = self.window_rects();
        let (id, _) = self.nodes.iter().find(|(id, node)| {
            live.contains(*id)
                && node.role == "ListBoxOption"
                && node.label.as_deref() == Some(label)
        })?;
        rects.get(id).copied()
    }

    fn contains_live_text(&self, needle: &str) -> bool {
        let live = self.live_ids();
        self.nodes.iter().any(|(id, node)| {
            live.contains(id)
                && (node.label.as_deref() == Some(needle) || node.value.as_deref() == Some(needle))
        })
    }
}

fn click_point<A: AppHandler>(harness: &mut Harness<A>, x: f32, y: f32) {
    let pt = Point::new(CssPx(x), CssPx(y));
    for action in [PointerAction::Pressed, PointerAction::Released] {
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action,
            event: PointerEvent::mouse(pt).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
    }
    harness.settle(8);
}

fn press_named<A: AppHandler>(harness: &mut Harness<A>, key: NamedKey, code: KeyCode) {
    for state in [KeyState::Pressed, KeyState::Released] {
        harness.deliver_to_first(SurfaceEvent::Key {
            state,
            event: KeyEvent::named(key, PhysicalKey::Code(code)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
    }
    harness.settle(6);
}

fn backspace_times<A: AppHandler>(harness: &mut Harness<A>, count: usize) {
    for _ in 0..count {
        for state in [KeyState::Pressed, KeyState::Released] {
            harness.deliver_to_first(SurfaceEvent::Key {
                state,
                event: KeyEvent::named(NamedKey::Backspace, PhysicalKey::Code(KeyCode::Backspace)),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
        }
    }
    harness.settle(8);
}

fn select_all_and_replace<A: AppHandler>(harness: &mut Harness<A>, text: &str) {
    for state in [KeyState::Pressed, KeyState::Released] {
        harness.deliver_to_first(SurfaceEvent::Key {
            state,
            event: KeyEvent::character("a"),
            modifiers: Modifiers::CONTROL,
            timestamp: Timestamp::ORIGIN,
        });
    }
    if text.is_empty() {
        backspace_times(harness, 1);
        return;
    }
    for ch in text.chars() {
        let ev = KeyEvent::character(ch.to_string());
        for state in [KeyState::Pressed, KeyState::Released] {
            harness.deliver_to_first(SurfaceEvent::Key {
                state,
                event: ev.clone(),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
        }
    }
    harness.settle(8);
}

#[test]
fn default_search_empty_text_localizes_via_core_catalog() {
    install().ok();
    let mounted = Mounted::new();
    mounted.with(|| {
        let gds = Gds::install(Scope::default());
        gds.i18n().install(Language::English).expect("en-US");
        assert_eq!(default_search_empty_text(), "No matches");
        gds.i18n().install(Language::Chinese).expect("zh-CN");
        assert_eq!(default_search_empty_text(), "没有匹配项");
    });
    mounted.unmount();
}

#[test]
fn prepared_catalogue_filters_keywords_and_computes_scroll_targets() {
    let catalogue = SearchCatalogue::from_options(build_600_font_options());
    assert_eq!(
        catalogue.labels.get("Sarasa UI SC").map(String::as_str),
        Some("Sarasa UI SC")
    );
    assert_eq!(
        catalogue.labels.get("__system__").map(String::as_str),
        Some("System default")
    );
    assert_eq!(catalogue.filter("").len(), 600);
    assert_eq!(catalogue.filter("sarasa cjk").len(), 1);
    assert_eq!(catalogue.filter("Sarasa").len(), 80);
    assert!(catalogue.filter("S").len() > 100);
    assert!(catalogue.filter("zzzz-no-font").is_empty());

    assert_eq!(
        target_scroll_offset(ScrollRequest::Top, 32.0, 376.0, 0.0),
        None
    );
    assert_eq!(
        target_scroll_offset(ScrollRequest::Top, 32.0, 376.0, 128.0),
        Some(0.0)
    );
    assert_eq!(
        target_scroll_offset(ScrollRequest::RevealIndex(2), 32.0, 376.0, 0.0),
        None
    );
    assert_eq!(
        target_scroll_offset(ScrollRequest::RevealIndex(12), 32.0, 376.0, 0.0),
        Some(40.0)
    );
    assert_eq!(
        target_scroll_offset(ScrollRequest::RevealIndex(1), 32.0, 376.0, 160.0),
        Some(32.0)
    );
}

#[test]
fn search_choice_field_virtualizes_600_fonts_opens_on_click_and_commits_keyboard_selection() {
    let value_slot: Rc<RefCell<Option<RwSignal<String, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let changes: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let value_view = Rc::clone(&value_slot);
    let changes_view = Rc::clone(&changes);
    let value_driver = Rc::clone(&value_slot);
    let changes_driver = Rc::clone(&changes);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(640.0),
            DevicePx(520.0),
        )));
        let offscreen = harness.platform().offscreens()[0].clone();
        offscreen.set_a11y_listener(true);
        harness.settle(8);

        let mut tree = A11yTreeState::new();
        tree.sync(&offscreen);

        // 1. Closed state: shows chosen label ("Sarasa UI SC") with ZERO option DOM nodes.
        let (combo_id, combo) = tree.combobox();
        assert_eq!(combo.is_expanded, Some(false));
        assert_eq!(combo.value.as_deref(), Some("Sarasa UI SC"));
        assert_eq!(tree.live_role_count("ListBox"), 0);
        assert_eq!(
            tree.live_role_count("ListBoxOption"),
            0,
            "closed SearchChoiceField must not mount hidden catalogue or option DOM nodes"
        );

        // 2. Clicking the closed combobox opens the popup, scrolls to chosen option (#429),
        //    and mounts only the virtualized viewport window (<= 24 rows, never 600).
        let rects = tree.window_rects();
        let (x0, y0, x1, y1) = rects.get(&combo_id).copied().expect("combobox bounds");
        click_point(&mut harness, (x0 + x1) * 0.5, (y0 + y1) * 0.5);
        tree.sync(&offscreen);

        assert_eq!(tree.combobox().1.is_expanded, Some(true));
        assert_eq!(tree.live_role_count("ListBox"), 1);
        let open_mounted = tree.live_role_count("ListBoxOption");
        assert!(
            (1..=24).contains(&open_mounted),
            "opening 600-option popup must mount only virtualized window (<= 24), got {open_mounted}"
        );
        assert_eq!(tree.active_option_label(), Some("Sarasa UI SC"));
        assert_eq!(tree.option_is_selected("Sarasa UI SC"), Some(true));

        // 3. Filtering 600 options from "Sarasa UI SC" -> "Sarasa" -> "S" -> "" keeps
        //    mounted option DOM nodes strictly bounded (<= 24) at every step.
        select_all_and_replace(&mut harness, "Sarasa UI SC");
        tree.sync(&offscreen);
        assert_eq!(tree.live_role_count("ListBoxOption"), 1);
        assert_eq!(tree.active_option_label(), Some("Sarasa UI SC"));

        // Delete " UI SC" (6 chars) -> "Sarasa" (80 matches).
        backspace_times(&mut harness, 6);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.value.as_deref(), Some("Sarasa"));
        let sarasa_mounted = tree.live_role_count("ListBoxOption");
        assert!(
            (1..=24).contains(&sarasa_mounted),
            "filtering 'Sarasa' (80 matches) must mount <= 24 rows, got {sarasa_mounted}"
        );
        assert_eq!(tree.active_option_label(), Some("Sarasa Gothic 000"));

        // Delete "arasa" (5 chars) -> "S" (120+ matches).
        backspace_times(&mut harness, 5);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.value.as_deref(), Some("S"));
        let s_mounted = tree.live_role_count("ListBoxOption");
        assert!(
            (1..=24).contains(&s_mounted),
            "deleting down to 'S' (120+ matches) must mount <= 24 rows, got {s_mounted}"
        );

        // Delete final "S" -> "" (all 600 options match!).
        backspace_times(&mut harness, 1);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.value.as_deref(), Some(""));
        let all_mounted = tree.live_role_count("ListBoxOption");
        assert!(
            (1..=24).contains(&all_mounted),
            "deleting down to '' (all 600 fonts) must mount <= 24 rows, got {all_mounted}"
        );
        assert_eq!(tree.active_option_label(), Some("System default"));

        // 4. ArrowDown / ArrowUp / wrap-to-end / Home / Escape navigation.
        press_named(&mut harness, NamedKey::ArrowDown, KeyCode::ArrowDown);
        tree.sync(&offscreen);
        assert_eq!(tree.active_option_label(), Some("Adwaita Sans 000"));

        press_named(&mut harness, NamedKey::ArrowUp, KeyCode::ArrowUp);
        tree.sync(&offscreen);
        assert_eq!(tree.active_option_label(), Some("System default"));

        // Wrapping ArrowUp from index 0 jumps to index 599 and scrolls virtual window cleanly.
        press_named(&mut harness, NamedKey::ArrowUp, KeyCode::ArrowUp);
        tree.sync(&offscreen);
        let end_mounted = tree.live_role_count("ListBoxOption");
        assert!(
            (1..=24).contains(&end_mounted),
            "scrolling to end of 600 options must mount <= 24 rows, got {end_mounted}"
        );
        assert_eq!(tree.active_option_label(), Some("Zed Mono 129"));

        press_named(&mut harness, NamedKey::Home, KeyCode::Home);
        tree.sync(&offscreen);
        assert_eq!(tree.active_option_label(), Some("System default"));

        press_named(&mut harness, NamedKey::PageDown, KeyCode::PageDown);
        tree.sync(&offscreen);
        assert_eq!(tree.active_option_label(), Some("Adwaita Sans 009"));

        press_named(&mut harness, NamedKey::PageUp, KeyCode::PageUp);
        tree.sync(&offscreen);
        assert_eq!(tree.active_option_label(), Some("System default"));

        press_named(&mut harness, NamedKey::End, KeyCode::End);
        tree.sync(&offscreen);
        assert_eq!(tree.active_option_label(), Some("Zed Mono 129"));

        // Escape cancels query, closes popup, and restores chosen label without mutating value.
        press_named(&mut harness, NamedKey::Escape, KeyCode::Escape);
        harness.settle(16);
        tree.sync(&offscreen);
        let sig = value_driver.borrow().expect("value signal");
        assert_eq!(tree.combobox().1.is_expanded, Some(false));
        assert_eq!(tree.combobox().1.value.as_deref(), Some("Sarasa UI SC"));
        assert_eq!(sig.get_untracked(), "Sarasa UI SC");
        assert!(changes_driver.borrow().is_empty());

        // 5. Re-open by clicking the right-end chevron zone, filter "Noto" (150 matches),
        //    ArrowDown + Enter commits value & on_change.
        click_point(&mut harness, x1 - 8.0, (y0 + y1) * 0.5);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.is_expanded, Some(true));

        select_all_and_replace(&mut harness, "Noto");
        tree.sync(&offscreen);
        let noto_mounted = tree.live_role_count("ListBoxOption");
        assert!(
            (1..=24).contains(&noto_mounted),
            "filtering 'Noto' (150 matches) must mount <= 24 rows, got {noto_mounted}"
        );
        assert_eq!(tree.active_option_label(), Some("Noto Sans 000"));

        press_named(&mut harness, NamedKey::ArrowDown, KeyCode::ArrowDown);
        tree.sync(&offscreen);
        assert_eq!(tree.active_option_label(), Some("Noto Sans 001"));

        press_named(&mut harness, NamedKey::Enter, KeyCode::Enter);
        harness.settle(16);
        tree.sync(&offscreen);
        assert_eq!(sig.get_untracked(), "font-noto-001");
        assert_eq!(*changes_driver.borrow(), vec!["font-noto-001".to_owned()]);
        assert_eq!(tree.combobox().1.is_expanded, Some(false));
        assert_eq!(tree.combobox().1.value.as_deref(), Some("Noto Sans 001"));

        // 6. Zero matches shows empty_text with 0 option nodes; outside press dismisses & restores.
        select_all_and_replace(&mut harness, "zzzz-missing");
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.is_expanded, Some(true));
        assert_eq!(tree.live_role_count("ListBoxOption"), 0);
        assert!(tree.contains_live_text("No matching fonts"));

        click_point(&mut harness, 600.0, 500.0);
        harness.settle(16);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.is_expanded, Some(false));
        assert_eq!(tree.combobox().1.value.as_deref(), Some("Noto Sans 001"));

        // 7. Clicking an option row directly in the virtualized popup commits & closes cleanly.
        click_point(&mut harness, (x0 + x1) * 0.5, (y0 + y1) * 0.5);
        tree.sync(&offscreen);
        let (ox0, oy0, ox1, oy1) = tree
            .option_rect("Noto Sans 002")
            .expect("Noto Sans 002 visible in virtualized window around Noto Sans 001");
        click_point(&mut harness, (ox0 + ox1) * 0.5, (oy0 + oy1) * 0.5);
        harness.settle(16);
        tree.sync(&offscreen);
        assert_eq!(sig.get_untracked(), "font-noto-002");
        assert_eq!(
            *changes_driver.borrow(),
            vec!["font-noto-001".to_owned(), "font-noto-002".to_owned()]
        );
        assert_eq!(tree.combobox().1.is_expanded, Some(false));
        assert_eq!(tree.combobox().1.value.as_deref(), Some("Noto Sans 002"));

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("search-choice-virtualized-test")
        .with_fonts(Fonts::shipped_only())
        .with_size(640.0, 520.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let value = RwSignal::new_local("Sarasa UI SC".to_owned());
            let options = RwSignal::new_local(build_600_font_options());
            let log = Rc::clone(&changes_view);
            *value_view.borrow_mut() = Some(value);
            view! {
                column(style:padding = "16px", style:width = "280px") {
                    SearchChoiceField(
                        value = value,
                        options = options,
                        placeholder = "Select font",
                        empty_text = "No matching fonts".to_owned(),
                        label = "Font family",
                        on_change = UnsyncCallback::new(move |chosen: String| {
                            log.borrow_mut().push(chosen);
                        }),
                    )
                }
            }
        })
        .expect("headless SearchChoiceField test ran");
}

#[test]
fn headless_input_field_supports_leading_icon_compact_height_and_clear_button() {
    use std::cell::Cell;

    use super::InputFieldProps;
    use crate::ui::icon::IconName;

    let query_slot: Rc<RefCell<Option<RwSignal<String, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let compact_ref: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let regular_ref: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let cleared = Rc::new(Cell::new(0_usize));

    let query_view = Rc::clone(&query_slot);
    let compact_view = Rc::clone(&compact_ref);
    let regular_view = Rc::clone(&regular_ref);
    let cleared_view = Rc::clone(&cleared);

    let query_driver = Rc::clone(&query_slot);
    let compact_driver = Rc::clone(&compact_ref);
    let regular_driver = Rc::clone(&regular_ref);
    let cleared_driver = Rc::clone(&cleared);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(320.0),
            DevicePx(160.0),
        )));
        if let Some(surface) = harness.platform().offscreens().first() {
            surface.set_a11y_listener(true);
        }
        harness.settle(8);

        let compact_node = compact_driver.borrow().expect("compact node");
        let regular_node = regular_driver.borrow().expect("regular node");
        let compact_h = compact_node
            .window_bounds()
            .expect("compact bounds")
            .size
            .height
            .0
            / compact_node.scale().max(1.0);
        let regular_h = regular_node
            .window_bounds()
            .expect("regular bounds")
            .size
            .height
            .0
            / regular_node.scale().max(1.0);
        assert!(
            (compact_h - 30.0).abs() <= 2.5 && regular_h > compact_h + 2.0,
            "compact InputField (32px pill) should be shorter than regular (36px pill): compact={compact_h}, regular={regular_h}"
        );

        let offscreen = harness.platform().offscreens()[0].clone();
        let query = query_driver.borrow().expect("query signal");

        let mut nodes = HashMap::new();
        let mut root_id = None;
        for update in offscreen.take_a11y_log() {
            if let Some(tree) = update.tree {
                root_id = Some(tree.root);
            }
            for (id, node) in update.nodes {
                nodes.insert(id, node);
            }
        }
        assert!(
            !nodes.values().any(|n| n.label() == Some("Clear")),
            "Clear button must stay hidden when InputField is empty"
        );

        query.set("documents".to_owned());
        harness.settle(8);
        for update in offscreen.take_a11y_log() {
            if let Some(tree) = update.tree {
                root_id = Some(tree.root);
            }
            for (id, node) in update.nodes {
                nodes.insert(id, node);
            }
        }
        let r_id = root_id.expect("a11y root");
        let r_node = nodes.get(&r_id).expect("root node");
        let mut stack: Vec<(_, (f64, f64))> =
            r_node.children().iter().map(|&c| (c, (0.0, 0.0))).collect();
        let mut clear_rect = None;
        while let Some((id, (ox, oy))) = stack.pop() {
            let Some(node) = nodes.get(&id) else {
                continue;
            };
            let (nx, ny) = match node.transform() {
                Some(affine) => {
                    let c = affine.as_coeffs();
                    (ox + c[4], oy + c[5])
                }
                None => (ox, oy),
            };
            if node.label() == Some("Clear")
                && let Some(b) = node.bounds()
            {
                clear_rect = Some((
                    (nx + b.x0) as f32,
                    (ny + b.y0) as f32,
                    (nx + b.x1) as f32,
                    (ny + b.y1) as f32,
                ));
            }
            for &child in node.children() {
                stack.push((child, (nx, ny)));
            }
        }
        let clear_bounds = clear_rect.expect("Clear button mounted when query is non-empty");

        let pt = Point::new(
            CssPx((clear_bounds.0 + clear_bounds.2) * 0.5),
            CssPx((clear_bounds.1 + clear_bounds.3) * 0.5),
        );
        for action in [PointerAction::Pressed, PointerAction::Released] {
            harness.deliver_to_first(SurfaceEvent::Pointer {
                action,
                event: PointerEvent::mouse(pt).with_button(PointerButton::Primary),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
        }
        harness.settle(8);

        assert_eq!(query.get_untracked(), "");
        assert_eq!(cleared_driver.get(), 1);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("input-field-pill-test")
        .with_size(320.0, 160.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.i18n().install(Language::English).expect("en-US");
            let query = RwSignal::new_local(String::new());
            let c_ref = NodeRef::new();
            let r_ref = NodeRef::new();
            *query_view.borrow_mut() = Some(query);
            *compact_view.borrow_mut() = Some(c_ref);
            *regular_view.borrow_mut() = Some(r_ref);
            let cleared_cb = Rc::clone(&cleared_view);
            view! {
                column(style:width = "260px", style:gap = "8px") {
                    InputField(
                        value = query,
                        placeholder = "Filter this folder…",
                        leading_icon = IconName::Search,
                        clearable = true,
                        compact = true,
                        node_ref = c_ref,
                        on_clear = UnsyncCallback::new(move |()| {
                            cleared_cb.set(cleared_cb.get() + 1);
                        }),
                    )
                    InputField(
                        placeholder = "Regular field",
                        node_ref = r_ref,
                    )
                }
            }
        })
        .expect("headless InputField test ran");
}
