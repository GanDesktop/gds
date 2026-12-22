//! Multi-calendar projection via ICU4X (`icu_calendar`) plus decoupled read-only holiday feed presets.
//!
//! Core storage and timeline scheduling always remain Gregorian + UTC/IANA; secondary calendars
//! project on demand at the UI boundary.

use chrono::{Datelike as _, NaiveDate};
use icu_calendar::{AnyCalendar, AnyCalendarKind, Date, types::LeapStatus};
use serde::{Deserialize, Serialize};

/// Optional secondary calendar overlay displayed alongside Gregorian dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecondaryCalendar {
    #[default]
    None,
    Chinese,
    Islamic,
    Hebrew,
    Japanese,
    Persian,
}

impl SecondaryCalendar {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Chinese,
        Self::Islamic,
        Self::Hebrew,
        Self::Japanese,
        Self::Persian,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Chinese => "chinese",
            Self::Islamic => "islamic",
            Self::Hebrew => "hebrew",
            Self::Japanese => "japanese",
            Self::Persian => "persian",
        }
    }

    #[must_use]
    pub fn from_str_opt(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" | "" => Some(Self::None),
            "chinese" | "lunar" => Some(Self::Chinese),
            "islamic" | "hijri" => Some(Self::Islamic),
            "hebrew" => Some(Self::Hebrew),
            "japanese" => Some(Self::Japanese),
            "persian" | "jalali" => Some(Self::Persian),
            _ => None,
        }
    }

    #[must_use]
    pub const fn any_calendar_kind(self) -> Option<AnyCalendarKind> {
        match self {
            Self::None => None,
            Self::Chinese => Some(AnyCalendarKind::Chinese),
            Self::Islamic => Some(AnyCalendarKind::HijriTabularTypeIIFriday),
            Self::Hebrew => Some(AnyCalendarKind::Hebrew),
            Self::Japanese => Some(AnyCalendarKind::Japanese),
            Self::Persian => Some(AnyCalendarKind::Persian),
        }
    }

    #[must_use]
    pub fn any_calendar(self) -> Option<AnyCalendar> {
        self.any_calendar_kind().map(AnyCalendar::new)
    }
}

/// Compact and full labels projected onto a Gregorian calendar day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondaryDateLabel {
    pub short: String,
    pub full: String,
    pub is_festival: bool,
    pub is_month_start: bool,
}

/// Decoupled public holiday `.ics` subscription feed preset (stored as a read-only calendar layer
/// rather than hardcoded into the scheduling engine).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HolidayFeedPreset {
    pub id: &'static str,
    pub name_en: &'static str,
    pub name_zh: &'static str,
    pub url: &'static str,
}

pub const HOLIDAY_PRESETS: &[HolidayFeedPreset] = &[
    HolidayFeedPreset {
        id: "cn",
        name_en: "China Mainland Public Holidays",
        name_zh: "中国大陆法定节假日",
        url: "https://calendar.google.com/calendar/ical/zh-cn.china%23holiday%40group.v.calendar.google.com/public/basic.ics",
    },
    HolidayFeedPreset {
        id: "hk",
        name_en: "Hong Kong Public Holidays",
        name_zh: "中国香港公众假期",
        url: "https://calendar.google.com/calendar/ical/en.hong_kong%23holiday%40group.v.calendar.google.com/public/basic.ics",
    },
    HolidayFeedPreset {
        id: "tw",
        name_en: "Taiwan Public Holidays",
        name_zh: "中国台湾公众假期",
        url: "https://calendar.google.com/calendar/ical/zh-tw.taiwan%23holiday%40group.v.calendar.google.com/public/basic.ics",
    },
    HolidayFeedPreset {
        id: "us",
        name_en: "United States Holidays",
        name_zh: "美国法定节假日",
        url: "https://calendar.google.com/calendar/ical/en.usa%23holiday%40group.v.calendar.google.com/public/basic.ics",
    },
    HolidayFeedPreset {
        id: "jp",
        name_en: "Japan Public Holidays",
        name_zh: "日本公众假期",
        url: "https://calendar.google.com/calendar/ical/en.japanese%23holiday%40group.v.calendar.google.com/public/basic.ics",
    },
    HolidayFeedPreset {
        id: "de",
        name_en: "Germany Public Holidays",
        name_zh: "德国公众假期",
        url: "https://calendar.google.com/calendar/ical/en.german%23holiday%40group.v.calendar.google.com/public/basic.ics",
    },
    HolidayFeedPreset {
        id: "gb",
        name_en: "United Kingdom Holidays",
        name_zh: "英国公众假期",
        url: "https://calendar.google.com/calendar/ical/en.uk%23holiday%40group.v.calendar.google.com/public/basic.ics",
    },
];

/// Projects a Gregorian `NaiveDate` into the requested secondary calendar label.
/// Returns `None` when `kind` is [`SecondaryCalendar::None`] or outside ICU4X's valid range.
#[must_use]
pub fn project_secondary_date(
    date: NaiveDate,
    kind: SecondaryCalendar,
) -> Option<SecondaryDateLabel> {
    let cal = kind.any_calendar()?;
    let iso = Date::try_new_iso(
        date.year(),
        u8::try_from(date.month()).ok()?,
        u8::try_from(date.day()).ok()?,
    )
    .ok()?;
    let target = iso.to_calendar(cal);
    match kind {
        SecondaryCalendar::None => None,
        SecondaryCalendar::Chinese => Some(project_chinese(date, &target)),
        SecondaryCalendar::Islamic => Some(project_islamic(&target)),
        SecondaryCalendar::Hebrew => Some(project_hebrew(&target)),
        SecondaryCalendar::Japanese => Some(project_japanese(&target)),
        SecondaryCalendar::Persian => Some(project_persian(&target)),
    }
}

fn project_chinese(date: NaiveDate, target: &Date<AnyCalendar>) -> SecondaryDateLabel {
    let month_info = target.month();
    let month_num = month_info.number();
    let is_leap = month_info.to_input().is_leap();
    let day = target.day_of_month().0;
    let related_iso = target.year().extended_year();

    let month_name = chinese_month_name(month_num, is_leap);
    let day_name = chinese_day_name(day);

    let is_chuxi = !is_leap
        && month_num == 12
        && date
            .succ_opt()
            .and_then(|next| {
                Date::try_new_iso(
                    next.year(),
                    u8::try_from(next.month()).ok()?,
                    u8::try_from(next.day()).ok()?,
                )
                .ok()
            })
            .is_some_and(|next_iso| {
                let next_cn = next_iso.to_calendar(AnyCalendar::new(AnyCalendarKind::Chinese));
                next_cn.month().number() == 1
                    && !next_cn.month().to_input().is_leap()
                    && next_cn.day_of_month().0 == 1
            });

    let festival = if is_chuxi {
        Some("除夕")
    } else if !is_leap {
        chinese_festival(month_num, day)
    } else {
        None
    };
    let solar_term = chinese_solar_term_cst(date);

    let is_month_start = day == 1;
    let is_festival = festival.is_some() || solar_term.is_some();
    let short = if let Some(fest) = festival {
        fest.to_owned()
    } else if let Some(term) = solar_term {
        term.to_owned()
    } else if is_month_start {
        month_name.clone()
    } else {
        day_name.to_owned()
    };

    let (stem, branch, zodiac) = ganzhi_year(related_iso);
    let mut full = format!("{stem}{branch}{zodiac}年 {month_name}{day_name}");
    if let Some(fest) = festival {
        full.push_str(" · ");
        full.push_str(fest);
    }
    if let Some(term) = solar_term {
        full.push_str(" · ");
        full.push_str(term);
    }

    SecondaryDateLabel {
        short,
        full,
        is_festival,
        is_month_start,
    }
}

fn chinese_month_name(month: u8, is_leap: bool) -> String {
    const NAMES: [&str; 12] = [
        "正月", "二月", "三月", "四月", "五月", "六月", "七月", "八月", "九月", "十月", "冬月",
        "腊月",
    ];
    let base = NAMES
        .get(usize::from(month.saturating_sub(1)))
        .copied()
        .unwrap_or("月");
    if is_leap {
        format!("闰{base}")
    } else {
        base.to_owned()
    }
}

fn chinese_day_name(day: u8) -> &'static str {
    const DAYS: [&str; 30] = [
        "初一", "初二", "初三", "初四", "初五", "初六", "初七", "初八", "初九", "初十", "十一",
        "十二", "十三", "十四", "十五", "十六", "十七", "十八", "十九", "二十", "廿一", "廿二",
        "廿三", "廿四", "廿五", "廿六", "廿七", "廿八", "廿九", "三十",
    ];
    DAYS.get(usize::from(day.saturating_sub(1)))
        .copied()
        .unwrap_or("初一")
}

fn chinese_festival(month: u8, day: u8) -> Option<&'static str> {
    match (month, day) {
        (1, 1) => Some("春节"),
        (1, 15) => Some("元宵"),
        (5, 5) => Some("端午"),
        (7, 7) => Some("七夕"),
        (7, 15) => Some("中元"),
        (8, 15) => Some("中秋"),
        (9, 9) => Some("重阳"),
        (12, 8) => Some("腊八"),
        _ => None,
    }
}

fn ganzhi_year(related_iso: i32) -> (&'static str, &'static str, &'static str) {
    const STEMS: [&str; 10] = ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];
    const BRANCHES: [&str; 12] = [
        "子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥",
    ];
    const ZODIAC: [&str; 12] = [
        "鼠", "牛", "虎", "兔", "龙", "蛇", "马", "羊", "猴", "鸡", "狗", "猪",
    ];
    let idx = (related_iso - 4).rem_euclid(60) as usize;
    (
        STEMS[idx % STEMS.len()],
        BRANCHES[idx % BRANCHES.len()],
        ZODIAC[idx % ZODIAC.len()],
    )
}

/// Detects which of the 24 solar terms occurs on `date` in China Standard Time (UTC+8)
/// using Meeus apparent geocentric ecliptic solar longitude crossing a 15° boundary.
fn chinese_solar_term_cst(date: NaiveDate) -> Option<&'static str> {
    const TERMS: [&str; 24] = [
        "春分", "清明", "谷雨", "立夏", "小满", "芒种", "夏至", "小暑", "大暑", "立秋", "处暑",
        "白露", "秋分", "寒露", "霜降", "立冬", "小雪", "大雪", "冬至", "小寒", "大寒", "立春",
        "雨水", "惊蛰",
    ];
    // 1970-01-01 is CE day 719_163 (JD 2_440_587.5 at 00:00 UTC). Shift -8h for CST 00:00.
    let days_since_unix = f64::from(date.num_days_from_ce() - 719_163);
    // Approximate modern ΔT (+69s) to align UT1/UTC with TT used by Meeus polynomial.
    let jd_start = 2_440_587.5 + days_since_unix - (8.0 / 24.0) + (69.0 / 86_400.0);
    let jd_end = jd_start + 1.0;

    let sector_start = (solar_longitude_deg(jd_start) / 15.0).floor() as i32;
    let sector_end = (solar_longitude_deg(jd_end) / 15.0).floor() as i32;
    if sector_start == sector_end {
        return None;
    }
    let idx = sector_end.rem_euclid(24) as usize;
    TERMS.get(idx).copied()
}

fn solar_longitude_deg(jd: f64) -> f64 {
    let t = (jd - 2_451_545.0) / 36_525.0;
    let l0 = 280.466_46 + 36_000.769_83 * t + 0.000_303_2 * t * t;
    let m = 357.529_11 + 35_999.050_29 * t - 0.000_153_7 * t * t;
    let m_rad = m.to_radians();
    let eq_center = (1.914_602 - 0.004_817 * t - 0.000_014 * t * t) * m_rad.sin()
        + (0.019_993 - 0.000_101 * t) * (2.0 * m_rad).sin()
        + 0.000_289 * (3.0 * m_rad).sin();
    let sun_long = l0 + eq_center;
    let omega = 125.04 - 1_934.136 * t;
    let apparent = sun_long - 0.005_69 - 0.004_78 * omega.to_radians().sin();
    apparent.rem_euclid(360.0)
}

fn project_islamic(target: &Date<AnyCalendar>) -> SecondaryDateLabel {
    const ABBR: [&str; 12] = [
        "Muh", "Saf", "Rab1", "Rab2", "Jum1", "Jum2", "Raj", "Sha", "Ram", "Shaw", "DhuQ", "DhuH",
    ];
    const FULL: [&str; 12] = [
        "Muharram",
        "Safar",
        "Rabi' I",
        "Rabi' II",
        "Jumada I",
        "Jumada II",
        "Rajab",
        "Sha'ban",
        "Ramadan",
        "Shawwal",
        "Dhu al-Qi'dah",
        "Dhu al-Hijjah",
    ];
    let month_num = target.month().number();
    let idx = usize::from(month_num.saturating_sub(1));
    let abbr = ABBR.get(idx).copied().unwrap_or("Hij");
    let month_full = FULL.get(idx).copied().unwrap_or("Hijri");
    let day = target.day_of_month().0;
    let year = target.year().era_year_or_related_iso();
    let is_month_start = day == 1;
    let is_festival = matches!((month_num, day), (1, 1) | (9, 1) | (10, 1) | (12, 10));
    SecondaryDateLabel {
        short: if is_month_start {
            format!("{abbr} 1")
        } else {
            day.to_string()
        },
        full: format!("{day} {month_full} {year} AH"),
        is_festival,
        is_month_start,
    }
}

fn project_hebrew(target: &Date<AnyCalendar>) -> SecondaryDateLabel {
    // ICU4X Hebrew uses civil numbering: M01=Tishrei .. M05L=Adar I, M06=Adar / Adar II .. M12=Elul.
    let info = target.month();
    let month_num = info.number();
    let is_leap = info.to_input().is_leap();
    let leap_status = info.leap_status();
    let (abbr, month_full) = match (month_num, leap_status) {
        (1, _) => ("Tis", "Tishrei"),
        (2, _) => ("Hes", "Heshvan"),
        (3, _) => ("Kis", "Kislev"),
        (4, _) => ("Tev", "Tevet"),
        (5, LeapStatus::Leap) => ("Adr1", "Adar I"),
        (5, _) => ("Shv", "Shevat"),
        (6, LeapStatus::Base) => ("Adr2", "Adar II"),
        (6, _) => ("Adr", "Adar"),
        (7, _) => ("Nis", "Nisan"),
        (8, _) => ("Iyr", "Iyyar"),
        (9, _) => ("Siv", "Sivan"),
        (10, _) => ("Tam", "Tammuz"),
        (11, _) => ("Av", "Av"),
        (12, _) => ("Elu", "Elul"),
        _ => ("Heb", "Hebrew"),
    };
    let day = target.day_of_month().0;
    let year = target.year().era_year_or_related_iso();
    let is_month_start = day == 1;
    let is_festival = matches!(
        (month_num, is_leap, day),
        (1, false, 1) | (1, false, 10) | (7, false, 15)
    );
    SecondaryDateLabel {
        short: if is_month_start {
            format!("{abbr} 1")
        } else {
            day.to_string()
        },
        full: format!("{day} {month_full} {year} AM"),
        is_festival,
        is_month_start,
    }
}

fn project_japanese(target: &Date<AnyCalendar>) -> SecondaryDateLabel {
    let month_num = target.month().number();
    let day = target.day_of_month().0;
    let (era_abbr, era_label, era_year) = match target.year().era() {
        Some(era) => {
            let (abbr, label) = match era.era.as_str() {
                "reiwa" => ("R", "令和"),
                "heisei" => ("H", "平成"),
                "showa" => ("S", "昭和"),
                "taisho" => ("T", "大正"),
                "meiji" => ("M", "明治"),
                "bce" => ("BCE", "西暦前"),
                _ => ("CE", "西暦"),
            };
            (abbr, label, era.year)
        }
        None => ("CE", "西暦", target.year().extended_year()),
    };
    let is_month_start = day == 1;
    let is_festival = month_num == 1 && day == 1;
    SecondaryDateLabel {
        short: if is_month_start {
            format!("{era_abbr}{era_year}/{month_num}/1")
        } else {
            day.to_string()
        },
        full: format!("{era_label}{era_year}年{month_num}月{day}日"),
        is_festival,
        is_month_start,
    }
}

fn project_persian(target: &Date<AnyCalendar>) -> SecondaryDateLabel {
    const ABBR: [&str; 12] = [
        "Far", "Ord", "Kho", "Tir", "Mor", "Sha", "Meh", "Aba", "Aza", "Dey", "Bah", "Esf",
    ];
    const FULL: [&str; 12] = [
        "Farvardin",
        "Ordibehesht",
        "Khordad",
        "Tir",
        "Mordad",
        "Shahrivar",
        "Mehr",
        "Aban",
        "Azar",
        "Dey",
        "Bahman",
        "Esfand",
    ];
    let month_num = target.month().number();
    let idx = usize::from(month_num.saturating_sub(1));
    let abbr = ABBR.get(idx).copied().unwrap_or("Per");
    let month_full = FULL.get(idx).copied().unwrap_or("Persian");
    let day = target.day_of_month().0;
    let year = target.year().era_year_or_related_iso();
    let is_month_start = day == 1;
    let is_festival = month_num == 1 && day == 1;
    SecondaryDateLabel {
        short: if is_month_start {
            format!("{abbr} 1")
        } else {
            day.to_string()
        },
        full: format!("{day} {month_full} {year} AP"),
        is_festival,
        is_month_start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("valid date")
    }

    #[test]
    fn none_returns_none() {
        assert_eq!(
            project_secondary_date(d(2026, 2, 17), SecondaryCalendar::None),
            None
        );
    }

    #[test]
    fn chinese_lunar_new_year_and_chuxi_2026() {
        let cny = project_secondary_date(d(2026, 2, 17), SecondaryCalendar::Chinese)
            .expect("chinese date");
        assert_eq!(cny.short, "春节");
        assert!(cny.is_festival);
        assert!(cny.is_month_start);
        assert!(cny.full.contains("正月"), "full={}", cny.full);
        assert!(cny.full.contains("初一"), "full={}", cny.full);

        let eve = project_secondary_date(d(2026, 2, 16), SecondaryCalendar::Chinese)
            .expect("chinese eve");
        assert_eq!(eve.short, "除夕");
        assert!(eve.is_festival);
    }

    #[test]
    fn chinese_winter_solstice_2026() {
        let dec21 =
            project_secondary_date(d(2026, 12, 21), SecondaryCalendar::Chinese).expect("dec 21");
        let dec22 =
            project_secondary_date(d(2026, 12, 22), SecondaryCalendar::Chinese).expect("dec 22");
        assert!(
            dec21.short == "冬至" || dec22.short == "冬至",
            "expected 冬至 on 2026-12-21/22, got {:?} / {:?}",
            dec21.short,
            dec22.short
        );
        // CST (UTC+8): 2026-12-21 20:50 UTC == 2026-12-22 04:50 CST.
        assert_eq!(dec22.short, "冬至");
        assert!(dec22.is_festival);
    }

    #[test]
    fn chinese_leap_months_2023_and_2025() {
        // 2023 leap 2nd month started 2023-03-22.
        let leap2 = project_secondary_date(d(2023, 3, 22), SecondaryCalendar::Chinese)
            .expect("2023 leap 2");
        assert_eq!(leap2.short, "闰二月");
        assert!(leap2.is_month_start);

        // 2025 leap 6th month started 2025-07-25.
        let leap6 = project_secondary_date(d(2025, 7, 25), SecondaryCalendar::Chinese)
            .expect("2025 leap 6");
        assert_eq!(leap6.short, "闰六月");
        assert!(leap6.is_month_start);
    }

    #[test]
    fn other_secondary_calendars_produce_non_empty_labels() {
        for kind in [
            SecondaryCalendar::Islamic,
            SecondaryCalendar::Hebrew,
            SecondaryCalendar::Japanese,
            SecondaryCalendar::Persian,
        ] {
            let label = project_secondary_date(d(2026, 3, 21), kind).expect("projected date");
            assert!(!label.short.is_empty(), "{kind:?} short empty");
            assert!(!label.full.is_empty(), "{kind:?} full empty");
        }
        let jp = project_secondary_date(d(2026, 1, 1), SecondaryCalendar::Japanese)
            .expect("japanese new year");
        assert_eq!(jp.short, "R8/1/1");
        assert!(jp.full.contains("令和8年"));
        assert!(jp.is_festival);
    }

    #[test]
    fn holiday_presets_are_well_formed() {
        assert!(HOLIDAY_PRESETS.len() >= 7);
        for preset in HOLIDAY_PRESETS {
            assert!(!preset.id.is_empty());
            assert!(preset.url.starts_with("https://") || preset.url.starts_with("webcal://"));
        }
    }
}
