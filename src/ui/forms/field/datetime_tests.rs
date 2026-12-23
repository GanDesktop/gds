use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use chrono::{Datelike, NaiveDate, NaiveTime};
use zgui::app::Fonts;
use zgui::geom::{CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Memo, RwSignal, UnsyncCallback};
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Timestamp,
};
use zgui_platform_headless::{Harness, OffscreenSurface};

use super::datetime_model::{
    MonthYearOrder, WeekStartDay, build_month_cells, build_time_slots_in, days_in_month,
    format_date_display, format_date_display_in, format_month_year, format_month_year_in,
    format_relative_duration, format_relative_duration_in, format_time_display,
    format_year_label_in, month_full_label_in, month_short_label_in, month_year_order,
    month_year_order_in, parse_flexible_date, parse_flexible_time, shift_month,
    weekday_short_initials, weekday_short_initials_in,
};
use super::{DatePickerFieldProps, TimePickerFieldProps};
use crate::app::{Gds, test_support::noop_renderer};
use crate::i18n::{Catalog, Language};
use crate::service::task_manager::Scope;

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).expect("valid test date")
}

fn time(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).expect("valid test time")
}

#[test]
fn parse_flexible_date_accepts_expected_formats_and_rejects_invalid() {
    let reference = date(2027, 6, 15);
    assert_eq!(
        parse_flexible_date("2027-01-08", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("2027/1/8", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("2027.01.08", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("2027年1月8日", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("２０２７／０１／０８", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("20270108", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("1-8", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("1/8", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("1.8", reference),
        Some(date(2027, 1, 8))
    );
    assert_eq!(
        parse_flexible_date("1月8日", reference),
        Some(date(2027, 1, 8))
    );

    assert_eq!(parse_flexible_date("", reference), None);
    assert_eq!(parse_flexible_date("2027-02-29", reference), None);
    assert_eq!(parse_flexible_date("2027-13-01", reference), None);
    assert_eq!(parse_flexible_date("not-a-date", reference), None);
    assert_eq!(parse_flexible_date("20270230", reference), None);
}

#[test]
fn parse_flexible_date_round_trips_formatted_locales_and_english_months() {
    let reference = date(2027, 6, 15);
    let zh = Catalog::new(Language::Chinese, &[]).expect("zh-CN catalog");
    let en = Catalog::new(Language::English, &[]).expect("en-US catalog");
    for sample in [
        date(2026, 12, 13),
        date(2027, 1, 8),
        date(2024, 2, 29),
        date(2028, 3, 15),
        date(2030, 10, 31),
    ] {
        assert_eq!(
            parse_flexible_date(&format_date_display_in(&zh, sample), reference),
            Some(sample)
        );
        assert_eq!(
            parse_flexible_date(&format_date_display_in(&en, sample), reference),
            Some(sample)
        );
    }

    assert_eq!(
        parse_flexible_date("2027年1月9日 周五", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(
        parse_flexible_date("星期五, 2027年1月9日", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(
        parse_flexible_date("周五 1月9日", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(
        parse_flexible_date("Fri, Jan 9, 2027", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(
        parse_flexible_date("January 9, 2027", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(
        parse_flexible_date("9 Jan 2027", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(
        parse_flexible_date("9 January 2027", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(
        parse_flexible_date("Jan 9", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(
        parse_flexible_date("january 9", reference),
        Some(date(2027, 1, 9))
    );
    assert_eq!(parse_flexible_date("Jan 99, 2027", reference), None);
}

#[test]
fn parse_flexible_time_accepts_24h_12h_compact_and_fullwidth() {
    assert_eq!(parse_flexible_time("6:40"), Some(time(6, 40)));
    assert_eq!(parse_flexible_time("14:05"), Some(time(14, 5)));
    assert_eq!(parse_flexible_time("06:40"), Some(time(6, 40)));
    assert_eq!(parse_flexible_time("14：25"), Some(time(14, 25)));
    assert_eq!(parse_flexible_time("2:30pm"), Some(time(14, 30)));
    assert_eq!(parse_flexible_time("2:30 pm"), Some(time(14, 30)));
    assert_eq!(parse_flexible_time("230p"), Some(time(14, 30)));
    assert_eq!(parse_flexible_time("9a"), Some(time(9, 0)));
    assert_eq!(parse_flexible_time("9 am"), Some(time(9, 0)));
    assert_eq!(parse_flexible_time("12am"), Some(time(0, 0)));
    assert_eq!(parse_flexible_time("12pm"), Some(time(12, 0)));
    assert_eq!(parse_flexible_time("12:30 am"), Some(time(0, 30)));
    assert_eq!(parse_flexible_time("12:30 pm"), Some(time(12, 30)));
    assert_eq!(parse_flexible_time("930"), Some(time(9, 30)));
    assert_eq!(parse_flexible_time("0640"), Some(time(6, 40)));
    assert_eq!(parse_flexible_time("1425"), Some(time(14, 25)));
    assert_eq!(parse_flexible_time("9"), Some(time(9, 0)));
    assert_eq!(parse_flexible_time("14"), Some(time(14, 0)));
    assert_eq!(parse_flexible_time("０６：４３"), Some(time(6, 43)));

    assert_eq!(parse_flexible_time(""), None);
    assert_eq!(parse_flexible_time("24:00"), None);
    assert_eq!(parse_flexible_time("12:60"), None);
    assert_eq!(parse_flexible_time("13pm"), None);
    assert_eq!(parse_flexible_time("0am"), None);
    assert_eq!(parse_flexible_time("abc"), None);
}

#[test]
fn formatters_and_calendar_grid_cover_locales_and_leap_years() {
    let zh = Catalog::new(Language::Chinese, &[]).expect("zh-CN catalog");
    let en = Catalog::new(Language::English, &[]).expect("en-US catalog");
    let sample = date(2027, 1, 8);
    assert_eq!(format_date_display_in(&zh, sample), "2027年1月8日 周五");
    assert_eq!(format_date_display_in(&en, sample), "Fri, Jan 8, 2027");
    assert_eq!(format_month_year_in(&zh, 2027, 1), "2027年1月");
    assert_eq!(format_month_year_in(&en, 2027, 1), "January 2027");
    assert_eq!(month_year_order_in(&zh), MonthYearOrder::YearFirst);
    assert_eq!(month_year_order_in(&en), MonthYearOrder::MonthFirst);
    assert_eq!(format_year_label_in(&zh, 2027), "2027年");
    assert_eq!(format_year_label_in(&en, 2027), "2027");
    assert_eq!(month_short_label_in(&zh, 1), "1月");
    assert_eq!(month_short_label_in(&en, 12), "Dec");
    assert_eq!(month_full_label_in(&zh, 1), "1月");
    assert_eq!(month_full_label_in(&zh, 12), "12月");
    assert_eq!(month_full_label_in(&en, 1), "January");
    assert_eq!(month_full_label_in(&en, 12), "December");
    assert_eq!(month_full_label_in(&en, 0), "");
    assert_eq!(month_short_label_in(&zh, 13), "");
    assert_eq!(
        weekday_short_initials_in(&en, WeekStartDay::Monday)[0],
        "Mo"
    );
    assert_eq!(
        weekday_short_initials_in(&zh, WeekStartDay::Sunday)[0],
        "日"
    );
    assert_eq!(format_time_display(time(6, 40), true), "06:40");
    assert_eq!(format_time_display(time(6, 40), false), "6:40 AM");
    assert_eq!(format_time_display(time(14, 30), false), "2:30 PM");
    assert_eq!(format_time_display(time(0, 5), false), "12:05 AM");
    assert_eq!(format_time_display(time(12, 0), false), "12:00 PM");

    assert_eq!(format_relative_duration_in(&en, 0), "0 min");
    assert_eq!(format_relative_duration_in(&zh, 30), "30 分钟");
    assert_eq!(format_relative_duration_in(&en, 60), "1 hr");
    assert_eq!(format_relative_duration_in(&en, 120), "2 hrs");
    assert_eq!(format_relative_duration_in(&en, 90), "1.5 hrs");
    assert_eq!(format_relative_duration_in(&zh, 90), "1.5 小时");
    assert_eq!(format_relative_duration_in(&en, 75), "1h 15m");
    assert_eq!(format_relative_duration_in(&zh, 75), "1 小时 15 分");

    assert_eq!(shift_month(2027, 1, -1), (2026, 12));
    assert_eq!(shift_month(2026, 12, 1), (2027, 1));
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(2026, 2), 28);

    let leap_mon = build_month_cells(2024, 2, WeekStartDay::Monday);
    assert_eq!(leap_mon.len(), 42);
    assert_eq!(leap_mon.iter().filter(|c| c.in_month).count(), 29);
    assert_eq!(leap_mon[0].date, date(2024, 1, 29));

    let non_leap_sun = build_month_cells(2026, 2, WeekStartDay::Sunday);
    assert_eq!(non_leap_sun.len(), 42);
    assert_eq!(non_leap_sun.iter().filter(|c| c.in_month).count(), 28);
    assert_eq!(non_leap_sun[0].date, date(2026, 2, 1));
    assert_eq!(non_leap_sun[0].date.day(), 1);
}

#[test]
fn build_time_slots_supports_default_and_non_aligned_reference_start() {
    let en = Catalog::new(Language::English, &[]).expect("en-US catalog");
    let zh = Catalog::new(Language::Chinese, &[]).expect("zh-CN catalog");

    let default_slots = build_time_slots_in(&en, 15, true, None);
    assert_eq!(default_slots.len(), 96);
    assert_eq!(default_slots[0].time, time(0, 0));
    assert_eq!(default_slots[0].duration_hint, None);
    assert_eq!(default_slots[95].time, time(23, 45));

    let rel_en = build_time_slots_in(&en, 15, true, Some(time(6, 40)));
    assert_eq!(rel_en.len(), 96);
    assert_eq!(rel_en[0].time, time(6, 40));
    assert_eq!(rel_en[0].duration_hint.as_deref(), Some("0 min"));
    assert_eq!(rel_en[2].time, time(7, 10));
    assert_eq!(rel_en[2].duration_hint.as_deref(), Some("30 min"));
    assert_eq!(rel_en[4].time, time(7, 40));
    assert_eq!(rel_en[4].duration_hint.as_deref(), Some("1 hr"));

    let rel_zh = build_time_slots_in(&zh, 15, true, Some(time(6, 40)));
    assert_eq!(rel_zh[2].time, time(7, 10));
    assert_eq!(rel_zh[2].duration_hint.as_deref(), Some("30 分钟"));
    assert_eq!(rel_zh[4].duration_hint.as_deref(), Some("1 小时"));
}

#[test]
fn custom_fluent_catalog_formats_third_locale_without_rust_changes() {
    let ja = Catalog::new(
        Language::English,
        &[r#"
datetime-month-full-1 = 1月
datetime-month-short-1 = 1月
datetime-weekday-short-fri = 金
datetime-weekday-initial-mon = 月
datetime-weekday-initial-tue = 火
datetime-weekday-initial-wed = 水
datetime-weekday-initial-thu = 木
datetime-weekday-initial-fri = 金
datetime-weekday-initial-sat = 土
datetime-weekday-initial-sun = 日
datetime-date-display = { $year }年{ $month_num }月{ $day }日({ $weekday })
datetime-month-year = { $year }年{ $month_num }月
datetime-year-label = { $year }年
datetime-duration-minutes = { $minutes }分
datetime-duration-hours = { $hours }時間
datetime-duration-half-hours = { $hours }.5時間
datetime-duration-hours-minutes = { $hours }時間{ $minutes }分
"#],
    )
    .expect("custom third-locale Fluent catalog");

    let sample = date(2027, 1, 8);
    assert_eq!(format_date_display_in(&ja, sample), "2027年1月8日(金)");
    assert_eq!(format_month_year_in(&ja, 2027, 1), "2027年1月");
    assert_eq!(month_year_order_in(&ja), MonthYearOrder::YearFirst);
    assert_eq!(format_year_label_in(&ja, 2027), "2027年");
    assert_eq!(month_full_label_in(&ja, 1), "1月");
    assert_eq!(month_short_label_in(&ja, 1), "1月");
    assert_eq!(
        weekday_short_initials_in(&ja, WeekStartDay::Monday),
        ["月", "火", "水", "木", "金", "土", "日"]
    );
    assert_eq!(format_relative_duration_in(&ja, 30), "30分");
    assert_eq!(format_relative_duration_in(&ja, 60), "1時間");
    assert_eq!(format_relative_duration_in(&ja, 90), "1.5時間");
    assert_eq!(format_relative_duration_in(&ja, 75), "1時間15分");
    let slots = build_time_slots_in(&ja, 30, true, Some(time(9, 0)));
    assert_eq!(slots[3].duration_hint.as_deref(), Some("1.5時間"));
}

#[test]
fn active_locale_formatters_react_to_runtime_i18n_switches() {
    zgui::reactive::install().expect("install reactive runtime");
    let root = zgui::reactive::Mounted::new();
    root.with(|| {
        let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
        gds.i18n().install(Language::English).expect("en-US");

        let sample = date(2027, 1, 8);
        let date_label = Memo::new(move |_| format_date_display(sample));
        let heading = Memo::new(|_| format_month_year(2027, 1));
        let initials = Memo::new(|_| weekday_short_initials(WeekStartDay::Monday));
        let duration = Memo::new(|_| format_relative_duration(90));
        let order = Memo::new(|_| month_year_order());

        assert_eq!(date_label.get(), "Fri, Jan 8, 2027");
        assert_eq!(heading.get(), "January 2027");
        assert_eq!(initials.get()[0], "Mo");
        assert_eq!(duration.get(), "1.5 hrs");
        assert_eq!(order.get(), MonthYearOrder::MonthFirst);

        gds.i18n().install(Language::Chinese).expect("zh-CN");

        assert_eq!(date_label.get(), "2027年1月8日 周五");
        assert_eq!(heading.get(), "2027年1月");
        assert_eq!(initials.get()[0], "一");
        assert_eq!(duration.get(), "1.5 小时");
        assert_eq!(order.get(), MonthYearOrder::YearFirst);

        gds.i18n()
            .install(Language::English)
            .expect("restore en-US");
        assert_eq!(date_label.get(), "Fri, Jan 8, 2027");
        assert_eq!(order.get(), MonthYearOrder::MonthFirst);
    });
    root.unmount();
}

struct NodeSnap {
    role: String,
    label: Option<String>,
    value: Option<String>,
    is_expanded: Option<bool>,
    is_selected: Option<bool>,
    bounds: Option<(f64, f64, f64, f64)>,
    translate: (f64, f64),
    children: Vec<String>,
}

struct A11yTree {
    nodes: HashMap<String, NodeSnap>,
    root: Option<String>,
}

impl A11yTree {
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
                self.nodes.insert(
                    format!("{id:?}"),
                    NodeSnap {
                        role: format!("{:?}", node.role()),
                        label: node.label().map(str::to_owned),
                        value: node.value().map(str::to_owned),
                        is_expanded: node.is_expanded(),
                        is_selected: node.is_selected(),
                        bounds: node.bounds().map(|b| (b.x0, b.y0, b.x1, b.y1)),
                        translate,
                        children: node.children().iter().map(|c| format!("{c:?}")).collect(),
                    },
                );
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
            .map(|c| (c.clone(), (0.0_f64, 0.0_f64)))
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
            .expect("live ComboBox")
    }

    fn live_role_count(&self, role_name: &str) -> usize {
        let live = self.live_ids();
        self.nodes
            .iter()
            .filter(|(id, node)| live.contains(*id) && node.role == role_name)
            .count()
    }

    fn find_button_rect(&self, label: &str) -> Option<(f32, f32, f32, f32)> {
        let live = self.live_ids();
        let rects = self.window_rects();
        let (id, _) = self.nodes.iter().find(|(id, node)| {
            live.contains(*id) && node.role == "Button" && node.label.as_deref() == Some(label)
        })?;
        rects.get(id).copied()
    }

    fn find_option_rect(&self, label: &str) -> Option<(f32, f32, f32, f32)> {
        let live = self.live_ids();
        let rects = self.window_rects();
        let (id, _) = self.nodes.iter().find(|(id, node)| {
            live.contains(*id)
                && node.role == "ListBoxOption"
                && node.label.as_deref() == Some(label)
        })?;
        rects.get(id).copied()
    }

    fn find_option(&self, label: &str) -> Option<&NodeSnap> {
        let live = self.live_ids();
        self.nodes.iter().find_map(|(id, node)| {
            (live.contains(id)
                && node.role == "ListBoxOption"
                && node.label.as_deref() == Some(label))
            .then_some(node)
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

fn select_all_and_type<A: AppHandler>(harness: &mut Harness<A>, text: &str) {
    for state in [KeyState::Pressed, KeyState::Released] {
        harness.deliver_to_first(SurfaceEvent::Key {
            state,
            event: KeyEvent::character("a"),
            modifiers: Modifiers::CONTROL,
            timestamp: Timestamp::ORIGIN,
        });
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

fn press_named<A: AppHandler>(harness: &mut Harness<A>, key: NamedKey, code: KeyCode) {
    for state in [KeyState::Pressed, KeyState::Released] {
        harness.deliver_to_first(SurfaceEvent::Key {
            state,
            event: KeyEvent::named(key, PhysicalKey::Code(code)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
    }
    harness.settle(8);
}

#[test]
fn date_picker_opens_popover_picks_day_and_closes() {
    let value_slot: Rc<RefCell<Option<RwSignal<NaiveDate, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let changes: Rc<RefCell<Vec<NaiveDate>>> = Rc::new(RefCell::new(Vec::new()));
    let value_view = Rc::clone(&value_slot);
    let changes_view = Rc::clone(&changes);
    let value_driver = Rc::clone(&value_slot);
    let changes_driver = Rc::clone(&changes);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(480.0),
            DevicePx(520.0),
        )));
        let offscreen = harness.platform().offscreens()[0].clone();
        offscreen.set_a11y_listener(true);
        harness.settle(8);

        let mut tree = A11yTree::new();
        tree.sync(&offscreen);

        let (combo_id, combo) = tree.combobox();
        assert_eq!(combo.is_expanded, Some(false));
        assert_eq!(combo.value.as_deref(), Some("Fri, Jan 8, 2027"));
        assert_eq!(tree.live_role_count("Dialog"), 0);
        assert!(tree.find_button_rect("Sat, Jan 9, 2027").is_none());

        let (x0, y0, x1, y1) = tree.window_rects().get(&combo_id).copied().expect("bounds");
        click_point(&mut harness, (x0 + x1) * 0.5, (y0 + y1) * 0.5);
        tree.sync(&offscreen);

        assert_eq!(tree.combobox().1.is_expanded, Some(true));
        assert_eq!(tree.live_role_count("Dialog"), 1);
        let (dx0, dy0, dx1, dy1) = tree
            .find_button_rect("Sat, Jan 9, 2027")
            .expect("calendar day cell mounted");
        click_point(&mut harness, (dx0 + dx1) * 0.5, (dy0 + dy1) * 0.5);
        harness.settle(12);
        tree.sync(&offscreen);

        let sig = value_driver.borrow().expect("value signal");
        assert_eq!(sig.get_untracked(), date(2027, 1, 9));
        assert_eq!(*changes_driver.borrow(), vec![date(2027, 1, 9)]);
        assert_eq!(tree.combobox().1.is_expanded, Some(false));
        assert_eq!(tree.combobox().1.value.as_deref(), Some("Sat, Jan 9, 2027"));

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("date-picker-test")
        .with_fonts(Fonts::shipped_only())
        .with_size(480.0, 520.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.i18n().install(Language::English).expect("en-US");
            let value = RwSignal::new_local(date(2027, 1, 8));
            let today = Signal::stored_local(date(2027, 1, 8));
            let log = Rc::clone(&changes_view);
            *value_view.borrow_mut() = Some(value);
            view! {
                column(style:padding = "16px", style:width = "240px") {
                    DatePickerField(
                        value = value,
                        today = today,
                        on_change = UnsyncCallback::new(move |next: NaiveDate| {
                            log.borrow_mut().push(next);
                        }),
                    )
                }
            }
        })
        .expect("headless DatePickerField test ran");
}

#[test]
fn date_picker_month_and_year_dropdowns_update_view_without_closing() {
    let value_slot: Rc<RefCell<Option<RwSignal<NaiveDate, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let changes: Rc<RefCell<Vec<NaiveDate>>> = Rc::new(RefCell::new(Vec::new()));
    let value_view = Rc::clone(&value_slot);
    let changes_view = Rc::clone(&changes);
    let value_driver = Rc::clone(&value_slot);
    let changes_driver = Rc::clone(&changes);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(480.0),
            DevicePx(560.0),
        )));
        let offscreen = harness.platform().offscreens()[0].clone();
        offscreen.set_a11y_listener(true);
        harness.settle(8);

        let mut tree = A11yTree::new();
        tree.sync(&offscreen);

        let (combo_id, combo) = tree.combobox();
        assert_eq!(combo.is_expanded, Some(false));
        let (x0, y0, x1, y1) = tree.window_rects().get(&combo_id).copied().expect("bounds");
        click_point(&mut harness, (x0 + x1) * 0.5, (y0 + y1) * 0.5);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.is_expanded, Some(true));

        let (mx0, my0, mx1, my1) = tree
            .find_button_rect("Choose month (January)")
            .expect("month dropdown trigger");
        click_point(&mut harness, (mx0 + mx1) * 0.5, (my0 + my1) * 0.5);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.is_expanded, Some(true));
        let (ox0, oy0, ox1, oy1) = tree
            .find_option_rect("March")
            .expect("March option in month dropdown");
        click_point(&mut harness, (ox0 + ox1) * 0.5, (oy0 + oy1) * 0.5);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.is_expanded, Some(true));
        assert!(tree.find_option("March").is_none());
        assert!(tree.find_button_rect("Mon, Mar 15, 2027").is_some());

        let (yx0, yy0, yx1, yy1) = tree
            .find_button_rect("Choose year (2027)")
            .expect("year dropdown trigger");
        click_point(&mut harness, (yx0 + yx1) * 0.5, (yy0 + yy1) * 0.5);
        tree.sync(&offscreen);
        assert!(tree.find_option("2028").is_some());

        press_named(&mut harness, NamedKey::Escape, KeyCode::Escape);
        tree.sync(&offscreen);
        assert!(tree.find_option("2028").is_none());
        assert_eq!(tree.combobox().1.is_expanded, Some(true));

        let (yx0, yy0, yx1, yy1) = tree
            .find_button_rect("Choose year (2027)")
            .expect("year dropdown trigger reopened");
        click_point(&mut harness, (yx0 + yx1) * 0.5, (yy0 + yy1) * 0.5);
        tree.sync(&offscreen);
        let (yox0, yoy0, yox1, yoy1) = tree
            .find_option_rect("2028")
            .expect("2028 option in year dropdown");
        click_point(&mut harness, (yox0 + yox1) * 0.5, (yoy0 + yoy1) * 0.5);
        tree.sync(&offscreen);
        assert_eq!(tree.combobox().1.is_expanded, Some(true));

        let (dx0, dy0, dx1, dy1) = tree
            .find_button_rect("Wed, Mar 15, 2028")
            .expect("2028-03-15 day cell mounted");
        click_point(&mut harness, (dx0 + dx1) * 0.5, (dy0 + dy1) * 0.5);
        harness.settle(12);
        tree.sync(&offscreen);

        let sig = value_driver.borrow().expect("value signal");
        assert_eq!(sig.get_untracked(), date(2028, 3, 15));
        assert_eq!(*changes_driver.borrow(), vec![date(2028, 3, 15)]);
        assert_eq!(tree.combobox().1.is_expanded, Some(false));
        assert_eq!(
            tree.combobox().1.value.as_deref(),
            Some("Wed, Mar 15, 2028")
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("date-picker-dropdowns-test")
        .with_fonts(Fonts::shipped_only())
        .with_size(480.0, 560.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.i18n().install(Language::English).expect("en-US");
            let value = RwSignal::new_local(date(2027, 1, 8));
            let today = Signal::stored_local(date(2027, 1, 8));
            let log = Rc::clone(&changes_view);
            *value_view.borrow_mut() = Some(value);
            view! {
                column(style:padding = "16px", style:width = "240px") {
                    DatePickerField(
                        value = value,
                        today = today,
                        on_change = UnsyncCallback::new(move |next: NaiveDate| {
                            log.borrow_mut().push(next);
                        }),
                    )
                }
            }
        })
        .expect("headless DatePickerField dropdown test ran");
}

#[test]
fn time_picker_opens_shows_duration_hints_and_commits_typed_minute() {
    let value_slot: Rc<RefCell<Option<RwSignal<NaiveTime, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let changes: Rc<RefCell<Vec<NaiveTime>>> = Rc::new(RefCell::new(Vec::new()));
    let value_view = Rc::clone(&value_slot);
    let changes_view = Rc::clone(&changes);
    let value_driver = Rc::clone(&value_slot);
    let changes_driver = Rc::clone(&changes);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(480.0),
            DevicePx(520.0),
        )));
        let offscreen = harness.platform().offscreens()[0].clone();
        offscreen.set_a11y_listener(true);
        harness.settle(8);

        let mut tree = A11yTree::new();
        tree.sync(&offscreen);

        let (combo_id, combo) = tree.combobox();
        assert_eq!(combo.is_expanded, Some(false));
        assert_eq!(combo.value.as_deref(), Some("07:10"));
        assert_eq!(tree.live_role_count("ListBox"), 0);

        let (x0, y0, x1, y1) = tree.window_rects().get(&combo_id).copied().expect("bounds");
        click_point(&mut harness, (x0 + x1) * 0.5, (y0 + y1) * 0.5);
        tree.sync(&offscreen);

        assert_eq!(tree.combobox().1.is_expanded, Some(true));
        assert_eq!(tree.live_role_count("ListBox"), 1);
        let chosen_row = tree
            .find_option("07:10 (30 min)")
            .expect("relative duration hint row visible");
        assert_eq!(chosen_row.is_selected, Some(true));

        select_all_and_type(&mut harness, "6:43");
        press_named(&mut harness, NamedKey::Enter, KeyCode::Enter);
        harness.settle(12);
        tree.sync(&offscreen);

        let sig = value_driver.borrow().expect("value signal");
        assert_eq!(sig.get_untracked(), time(6, 43));
        assert_eq!(*changes_driver.borrow(), vec![time(6, 43)]);
        assert_eq!(tree.combobox().1.is_expanded, Some(false));
        assert_eq!(tree.combobox().1.value.as_deref(), Some("06:43"));

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("time-picker-test")
        .with_fonts(Fonts::shipped_only())
        .with_size(480.0, 520.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.i18n().install(Language::English).expect("en-US");
            let value = RwSignal::new_local(time(7, 10));
            let ref_start = Signal::stored_local(Some(time(6, 40)));
            let log = Rc::clone(&changes_view);
            *value_view.borrow_mut() = Some(value);
            view! {
                column(style:padding = "16px", style:width = "220px") {
                    TimePickerField(
                        value = value,
                        reference_start = ref_start,
                        on_change = UnsyncCallback::new(move |next: NaiveTime| {
                            log.borrow_mut().push(next);
                        }),
                    )
                }
            }
        })
        .expect("headless TimePickerField test ran");
}
