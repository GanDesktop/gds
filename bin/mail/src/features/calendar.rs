//! Display both the recipient's local clock and the sender's original time zone.
pub(crate) mod dav;
pub(crate) mod rsvp;
use crate::entities::calendar::{Period, When};
use chrono::{NaiveDateTime, TimeZone, Timelike};
use std::fmt::Display;

pub(crate) enum Dates {
    AllDay(String),
    Floating(String),
    Zoned { local: String, source: String },
}

fn wall(time: NaiveDateTime) -> String {
    time.format(if time.second() == 0 {
        "%Y-%m-%d %H:%M"
    } else {
        "%Y-%m-%d %H:%M:%S"
    })
    .to_string()
}
fn range(first: String, last: Option<String>) -> String {
    match last {
        Some(last) if first != last => format!("{first} → {last}"),
        _ => first,
    }
}
pub(crate) fn dates_in<T: TimeZone>(period: &Period, zone: &T) -> Dates
where
    T::Offset: Display,
{
    match &period.start {
        When::Date(start) => {
            let last = period.end.as_ref().and_then(|w| match w {
                When::Date(d) => d.pred_opt(),
                _ => None,
            });
            Dates::AllDay(range(start.to_string(), last.map(|d| d.to_string())))
        }
        When::Floating(start) => Dates::Floating(range(
            wall(*start),
            period.end.as_ref().and_then(|w| match w {
                When::Floating(t) => Some(wall(*t)),
                _ => None,
            }),
        )),
        When::Zoned { source, time } => {
            let display = |d: &chrono::DateTime<chrono::FixedOffset>| {
                format!("{} {}", wall(d.naive_local()), d.offset())
            };
            let local = |d: &chrono::DateTime<chrono::FixedOffset>| {
                display(&d.with_timezone(zone).fixed_offset())
            };
            let end = period.end.as_ref().and_then(|w| match w {
                When::Zoned { source, time } => Some((source, time)),
                _ => None,
            });
            let local = range(local(time), end.map(|(_, d)| local(d)));
            let original = range(
                format!("{} {}", source, display(time)),
                end.map(|(end_source, d)| {
                    if end_source == source {
                        display(d)
                    } else {
                        format!("{end_source} {}", display(d))
                    }
                }),
            );
            Dates::Zoned {
                local,
                source: original,
            }
        }
    }
}
