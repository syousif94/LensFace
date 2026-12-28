//! Text helpers for the voice assistant.

use crate::clock::{am_pm, civil, minute_of_day};
use alloc::format;
use alloc::string::String;

const DAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];
const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// `unix` seconds as a readable date and time, `offset` seconds east of UTC.
pub fn local_time(unix: i64, offset: i32) -> String {
    let days = (unix + offset as i64).div_euclid(86_400);
    let (year, month, day) = civil(days);
    format!(
        "{}, {} {day}, {year}, {}",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[month as usize - 1],
        am_pm(minute_of_day(unix, offset))
    )
}

/// A local time as seen from `now`, such as `Tomorrow 8:00 AM` or `Jan 12, 8:00 AM`.
pub fn when(at: i64, now: i64) -> String {
    let day = at.div_euclid(86_400);
    let time = am_pm(minute_of_day(at, 0));
    match day - now.div_euclid(86_400) {
        -1 => format!("Yesterday {time}"),
        0 => format!("Today {time}"),
        1 => format!("Tomorrow {time}"),
        2..=6 => format!("{} {time}", DAYS[day.rem_euclid(7) as usize]),
        _ => {
            let (_, month, d) = civil(day);
            format!("{} {d}, {time}", &MONTHS[month as usize - 1][..3])
        }
    }
}

/// Drop what shouldn't be read aloud: citations, link targets, bare URLs and Markdown marks.
pub fn speakable(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("([") {
            if let Some(end) = rest.find("))") {
                rest = &rest[end + 2..];
                continue;
            }
        }
        if c == '[' {
            if let Some((label, tail)) = rest[1..].split_once("](") {
                if let Some(end) = tail.find(')') {
                    out.push_str(label);
                    rest = &tail[end + 1..];
                    continue;
                }
            }
        }
        if rest.starts_with("http://") || rest.starts_with("https://") {
            rest = &rest[rest.find(char::is_whitespace).unwrap_or(rest.len())..];
            continue;
        }
        if !matches!(c, '*' | '#' | '`') {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    let mut clean = String::with_capacity(out.len());
    for word in out.split_whitespace() {
        if !clean.is_empty() && !matches!(word, "." | "," | "!" | "?" | ";" | ":") {
            clean.push(' ');
        }
        clean.push_str(word);
    }
    clean
}

/// The host part of a URL, without `www.`.
pub fn host(url: &str) -> &str {
    let h = url.split_once("://").map_or(url, |(_, r)| r);
    let h = h.split(['/', '?', '#']).next().unwrap_or(h);
    h.strip_prefix("www.").unwrap_or(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_across_leap_days_and_midnight() {
        assert_eq!(local_time(0, 0), "Thursday, January 1, 1970, 12:00 AM");
        assert_eq!(local_time(1_709_209_800, 0), "Thursday, February 29, 2024, 12:30 PM");
        assert_eq!(local_time(1_709_251_199, -28_800), "Thursday, February 29, 2024, 3:59 PM");
        assert_eq!(local_time(1_798_502_400, -28_800), "Monday, December 28, 2026, 4:00 PM");
        assert_eq!(local_time(1_798_761_600, 19_800), "Friday, January 1, 2027, 5:30 AM");
    }

    #[test]
    fn times_relative_to_today() {
        let now = 1_798_502_400 - 28_800; // Monday, December 28, 2026, 4:00 PM
        let day = 86_400;
        for (at, s) in [(now + 3600, "Today 5:00 PM"), (now + 8 * 3600, "Tomorrow 12:00 AM"), (now - day, "Yesterday 4:00 PM"), (now + 4 * day, "Friday 4:00 PM"), (now + 7 * day, "Jan 4, 4:00 PM")] {
            assert_eq!(when(at, now), s);
        }
    }

    #[test]
    fn replies_are_cleaned_for_speech() {
        assert_eq!(speakable("It's **62 degrees** in San Diego ([weather.gov](https://weather.gov/x?a=1))."), "It's 62 degrees in San Diego.");
        assert_eq!(speakable("See [the forecast](https://a.b/c) today."), "See the forecast today.");
        assert_eq!(speakable("# News\n- Go to https://x.y/z now"), "News - Go to now");
        assert_eq!(speakable("Array [1] and (this) stay, né?"), "Array [1] and (this) stay, né?");
    }

    #[test]
    fn hosts() {
        assert_eq!(host("https://www.nytimes.com/2026/12/a?b"), "nytimes.com");
        assert_eq!(host("example.org"), "example.org");
    }
}
