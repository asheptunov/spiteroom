use chrono::{Datelike, NaiveDate, NaiveTime};

/// Use the calendar date recorded by the camera. Do not shift a travel
/// photo into another day by interpreting it in the computer’s current zone.
pub(super) fn relative(day: &str, today: NaiveDate) -> String {
    let Ok(date) = NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return day.into();
    };
    let days = (today - date).num_days();
    let months = (today.year() - date.year()) * 12 + today.month() as i32
        - date.month() as i32
        - i32::from(today.day() < date.day());
    match days {
        ..=-1 => day.to_owned(),
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=13 => format!("{days} days ago"),
        _ if months < 1 => format!("{} weeks ago", days / 7),
        _ if months == 1 => "1 month ago".into(),
        _ if months < 12 => format!("{months} months ago"),
        _ if months < 24 => "1 year ago".into(),
        _ => format!("{} years ago", months / 12),
    }
}
pub(super) fn clock(s: &str) -> String {
    if let Ok(t) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M") {
        return t.format("%b %-d, %-I:%M %p").to_string();
    }
    NaiveTime::parse_from_str(s.get(..5).unwrap_or(s), "%H:%M")
        .map(|t| t.format("%-I:%M %p").to_string())
        .unwrap_or_else(|_| s.into())
}
#[test]
fn import_relative_calendar_days_and_time_ranges() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
    assert_eq!(relative("2026-12-27", today), "Yesterday");
    assert_eq!(relative("2026-07-11", today), "5 months ago");
    assert_eq!(clock("19:51:32"), "7:51 PM");
    assert_eq!(clock("2026-12-28 00:10"), "Dec 28, 12:10 AM");
}
