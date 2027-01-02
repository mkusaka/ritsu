//! Fixed-length dates for the Date header.
use alloc::{string::String, vec::Vec};
use core::{cell::RefCell, fmt::Write};
use std::time::{SystemTime, UNIX_EPOCH};

std::thread_local! {
    /// The last second that this thread formatted.
    static LAST: RefCell<(u64, String)> = const { RefCell::new((0, String::new())) };
}

/// Append the current time, as in [encode_dated_response](crate::encode_dated_response).
/// Each thread formats a second once.
pub fn write_date(out: &mut Vec<u8>) {
    let seconds = seconds(SystemTime::now());
    LAST.with_borrow_mut(|(last, text)| {
        if *last != seconds || text.is_empty() {
            text.clear();
            format(seconds, text);
            *last = seconds;
        }
        out.extend_from_slice(text.as_bytes());
    });
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Format a time as an IMF-fixdate such as `Sun, 06 Nov 1994 08:49:37 GMT`.
/// Times before 1970 are clamped to the epoch; times after year 9999 are
/// clamped to the last second of that year.
pub fn http_date(time: SystemTime) -> String {
    let mut text = String::new();
    format(seconds(time), &mut text);
    text
}

fn format(seconds: u64, text: &mut String) {
    // IMF-fixdate has exactly four year digits (RFC 9110 §5.6.7).
    let seconds = seconds.min(253_402_300_799);
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (days, second) = (seconds / 86_400, seconds % 86_400);
    // Count from March 1 of year zero so that leap days end a year.
    let shifted = days + 719_468;
    let (era, day) = (shifted / 146_097, shifted % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let month = (month + 2) % 12;
    let year = era * 400 + year + u64::from(month < 2);
    let written = write!(
        text,
        "{}, {date:02} {} {year:04} {:02}:{:02}:{:02} GMT",
        DAYS[(days % 7) as usize],
        MONTHS[month as usize],
        second / 3_600,
        second / 60 % 60,
        second % 60,
    );
    debug_assert!(written.is_ok(), "a string accepts everything");
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{borrow::ToOwned, format};

    #[test]
    fn dates_after_year_9999_still_have_four_year_digits() {
        let year_10000 = UNIX_EPOCH + std::time::Duration::from_secs(253_402_300_800);
        assert_eq!(
            http_date(year_10000 - std::time::Duration::from_secs(2)),
            "Fri, 31 Dec 9999 23:59:58 GMT"
        );
        assert_eq!(http_date(year_10000), "Fri, 31 Dec 9999 23:59:59 GMT");
    }

    #[test]
    fn a_cached_date_follows_the_clock() {
        LAST.set((1, "stale".to_owned()));
        let before = http_date(SystemTime::now());
        let mut out = b"x".to_vec();
        write_date(&mut out);
        write_date(&mut out);
        let after = http_date(SystemTime::now());
        let text = String::from_utf8(out).unwrap();
        // The second may change in between.
        let known = [&before, &after];
        let fits = |a, b| text == format!("x{a}{b}");
        assert!(
            known.iter().any(|a| known.iter().any(|b| fits(a, b))),
            "{text}"
        );
    }
}
