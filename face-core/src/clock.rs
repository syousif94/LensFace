//! Calendar arithmetic, and the RX8130 clock chip's register format.

use alloc::format;
use alloc::string::String;

/// Days since 1970 as (year, month, day).
pub fn civil(days: i64) -> (i64, u8, u8) {
    // years start in March here, so leap days fall at the end
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (month <= 2) as i64, month as u8, day as u8)
}

fn days(year: i64, month: u8, day: u8) -> i64 {
    let y = year - (month <= 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((month as i64 + 9) % 12) + 2) / 5 + day as i64 - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Minutes since midnight as `3:07 PM`.
pub fn am_pm(minutes: u16) -> String {
    let (h, m) = (minutes / 60 % 24, minutes % 60);
    format!("{}:{m:02} {}", (h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" })
}

/// Minutes since local midnight, `offset` seconds east of UTC.
pub fn minute_of_day(unix: i64, offset: i32) -> u16 {
    ((unix + offset as i64).rem_euclid(86_400) / 60) as u16
}

/// Seconds as `4:05`, or `1:04:05` from an hour up.
pub fn countdown(secs: i64) -> String {
    let s = secs.max(0);
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `2026-12-28T17:30` as seconds since 1970 on the same clock; seconds in the text are ignored.
pub fn parse_local(s: &str) -> Option<i64> {
    let (date, time) = s.trim().split_once(['T', ' '])?;
    let mut d = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (year, month, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (h, m) = (t.next()??, t.next()??);
    let ok = (2000..2100).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) && (0..24).contains(&h) && (0..60).contains(&m);
    if !ok {
        return None;
    }
    let n = days(year, month as u8, day as u8);
    (civil(n).2 == day as u8).then_some(n * 86_400 + h * 3600 + m * 60)
}

/// The reverse of [`parse_local`], to the minute.
pub fn format_local(secs: i64) -> String {
    let (year, month, day) = civil(secs.div_euclid(86_400));
    let m = secs.rem_euclid(86_400) / 60;
    format!("{year}-{month:02}-{day:02}T{:02}:{:02}", m / 60, m % 60)
}

/// Unix time as the chip's second, minute, hour, weekday, day, month and year registers.
pub fn to_registers(unix: i64) -> [u8; 7] {
    let bcd = |v: u8| (v / 10) << 4 | v % 10;
    let (d, s) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    let (year, month, day) = civil(d);
    let weekday = 1 << (d + 4).rem_euclid(7);
    [bcd((s % 60) as u8), bcd((s / 60 % 60) as u8), bcd((s / 3600) as u8), weekday, bcd(day), bcd(month), bcd((year % 100) as u8)]
}

/// The reverse of [`to_registers`]; `None` if they don't hold a date.
pub fn from_registers(r: &[u8; 7]) -> Option<i64> {
    let dec = |v: u8, max: u8| {
        let n = (v >> 4) * 10 + (v & 15);
        (v & 15 < 10 && n <= max).then_some(n)
    };
    let (s, m, h) = (dec(r[0] & 0x7F, 59)?, dec(r[1] & 0x7F, 59)?, dec(r[2] & 0x3F, 23)?);
    let (day, month, year) = (dec(r[4] & 0x3F, 31)?, dec(r[5] & 0x1F, 12)?, dec(r[6], 99)?);
    if day == 0 || month == 0 {
        return None;
    }
    let d = days(2000 + year as i64, month, day);
    (civil(d).2 == day).then_some(d * 86_400 + h as i64 * 3600 + m as i64 * 60 + s as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_round_trip() {
        for t in [946_684_800, 1_709_209_799, 1_709_251_199, 1_798_502_400, 4_102_444_799] {
            assert_eq!(from_registers(&to_registers(t)), Some(t));
        }
        // Monday, December 28, 2026, 13:05:09
        assert_eq!(to_registers(1_798_463_109), [0x09, 0x05, 0x13, 0b10, 0x28, 0x12, 0x26]);
    }

    #[test]
    fn nonsense_registers_are_refused() {
        assert_eq!(from_registers(&[0; 7]), None);
        assert_eq!(from_registers(&[0xFF; 7]), None);
        assert_eq!(from_registers(&[0, 0, 0, 1, 0x30, 0x02, 0x26]), None);
    }

    #[test]
    fn countdowns() {
        for (s, t) in [(-3, "0:00"), (9, "0:09"), (300, "5:00"), (3599, "59:59"), (3600, "1:00:00"), (86_400, "24:00:00")] {
            assert_eq!(countdown(s), t);
        }
    }

    #[test]
    fn local_times_are_parsed() {
        assert_eq!(parse_local("2026-12-28T16:00"), Some(1_798_502_400 - 28_800));
        assert_eq!(parse_local(" 2026-12-28 16:00:30 "), Some(1_798_502_400 - 28_800));
        assert_eq!(format_local(1_798_502_400 - 28_800 + 59), "2026-12-28T16:00");
        assert_eq!(parse_local(&format_local(1_709_251_140)), Some(1_709_251_140));
        for s in ["", "16:00", "2026-12-28", "2026-02-30T10:00", "2026-13-01T10:00", "2026-12-28T24:00", "2026-12-28T16:00Z"] {
            assert_eq!(parse_local(s), None, "{s}");
        }
    }

    #[test]
    fn twelve_hour_clock() {
        for (m, s) in [(0, "12:00 AM"), (61, "1:01 AM"), (719, "11:59 AM"), (720, "12:00 PM"), (907, "3:07 PM"), (1439, "11:59 PM")] {
            assert_eq!(am_pm(m), s);
        }
        assert_eq!(minute_of_day(1_798_502_400, -28_800), 16 * 60);
    }
}
