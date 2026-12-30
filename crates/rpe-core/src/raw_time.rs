pub(super) fn capture_time(s: &str, offset: Option<&str>) -> String {
    let mut local = normalize_datetime(s);
    if let Some(zone) = offset.map(str::trim) {
        let z = zone.as_bytes();
        if local.len() == 19
            && z.len() == 6
            && matches!(z[0], b'+' | b'-')
            && z[3] == b':'
            && z[1..3].iter().chain(&z[4..]).all(u8::is_ascii_digit)
            && &zone[1..3] < "24"
            && &zone[4..] < "60"
        {
            local.push_str(zone);
        }
    }
    local
}
#[test]
fn capture_offset_is_optional() {
    let t = "2026:10:25 01:30:00";
    assert_eq!(capture_time(t, Some("-07:00")), "2026-10-25T01:30:00-07:00");
    assert_eq!(capture_time(t, Some("  :  ")), "2026-10-25T01:30:00");
}
/// Convert EXIF "YYYY:MM:DD HH:MM:SS" into "YYYY-MM-DDTHH:MM:SS".
fn normalize_datetime(s: &str) -> String {
    if let Some((date, time)) = s.split_once(' ') {
        format!("{}T{}", date.replace(':', "-"), time)
    } else {
        s.to_string()
    }
}
