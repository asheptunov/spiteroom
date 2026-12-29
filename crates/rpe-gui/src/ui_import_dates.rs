use chrono::{Datelike, NaiveDate, NaiveTime};

/// Use the calendar date recorded by the camera. Do not shift a travel
/// photo into another day by interpreting it in the computer’s current zone.
pub(super) fn relative(day: &str, start: &str, end: &str, today: NaiveDate) -> String {
    let Ok(date) = NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return day.into();
    };
    let days = (today - date).num_days();
    let months = (today.year() - date.year()) * 12 + today.month() as i32
        - date.month() as i32
        - i32::from(today.day() < date.day());
    let age = match days {
        ..=-1 => return day.to_owned(),
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=13 => format!("{days} days ago"),
        _ if months < 1 => format!("{} weeks ago", days / 7),
        _ if months == 1 => "1 month ago".into(),
        _ if months < 12 => format!("{months} months ago"),
        _ if months < 24 => "1 year ago".into(),
        _ => format!("{} years ago", months / 12),
    };
    let clock = |s: &str| {
        NaiveTime::parse_from_str(s, "%H:%M")
            .map(|t| t.format("%-I:%M %p").to_string())
            .unwrap_or_else(|_| s.to_owned())
    };
    if end.len() > 5 {
        let next = chrono::NaiveDateTime::parse_from_str(end, "%Y-%m-%d %H:%M")
            .map(|t| t.format("%b %-d, %-I:%M %p").to_string())
            .unwrap_or_else(|_| end.to_owned());
        format!("{age} · {}–{next}", clock(start))
    } else if start == end {
        format!("{age} · {}", clock(start))
    } else {
        format!("{age} · {}–{}", clock(start), clock(end))
    }
}
#[test]
fn import_relative_calendar_days_and_time_ranges() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
    let when = |d| relative(d, "09:10", "09:10", today);
    assert_eq!(when("2026-12-28"), "Today · 9:10 AM");
    assert_eq!(when("2026-12-27"), "Yesterday · 9:10 AM");
    assert_eq!(when("2026-12-25"), "3 days ago · 9:10 AM");
    assert_eq!(when("2026-07-11"), "5 months ago · 9:10 AM");
    assert_eq!(
        relative("2026-12-27", "23:59", "2026-12-28 00:10", today),
        "Yesterday · 11:59 PM–Dec 28, 12:10 AM"
    );
}
