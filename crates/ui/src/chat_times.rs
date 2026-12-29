//! Times in the chat and in the chat list, in the user's own time zone.
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _, ZonedDateTime};

fn at(secs: i64, zone: &TimeZone) -> Option<ZonedDateTime> {
    let time = Timestamp::from_second(secs).ok()?;
    Some(time.to_zoned_datetime(zone.clone()))
}

/// The day a moment falls on here.
pub fn day(secs: i64) -> Option<Date> {
    Some(at(secs, &TimeZone::system())?.date())
}

/// "14:05"
pub fn clock(secs: i64) -> String {
    at(secs, &TimeZone::system()).map_or_else(String::new, |t| t.strftime("%H:%M").to_string())
}

/// "Monday 2 November 2026, 14:05"
pub fn full(secs: i64) -> String {
    at(secs, &TimeZone::system()).map_or_else(String::new, |t| {
        t.strftime("%A %-d %B %Y, %H:%M").to_string()
    })
}

/// How the line above the first message of a day reads.
pub fn day_name(day: Date, today: Date) -> String {
    let yesterday = today.checked_sub(1.day()).ok();
    let week = today.checked_sub(6.days()).ok();
    if day == today {
        "Today".into()
    } else if Some(day) == yesterday {
        "Yesterday".into()
    } else if day < today && week.is_some_and(|w| day >= w) {
        day.strftime("%A").to_string()
    } else if day.year() == today.year() {
        day.strftime("%A %-d %B").to_string()
    } else {
        day.strftime("%-d %B %Y").to_string()
    }
}

/// How long ago, as short as it gets: "now", "5m", "3h", "2d", then the date.
pub fn short(secs: i64, now: i64) -> String {
    short_in(secs, now, &TimeZone::system())
}

fn short_in(secs: i64, now: i64, zone: &TimeZone) -> String {
    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;
    match now - secs {
        s if s < 60 => return "now".into(),
        s if s < HOUR => return format!("{}m", s / 60),
        s if s < DAY => return format!("{}h", s / HOUR),
        s if s < 7 * DAY => return format!("{}d", s / DAY),
        _ => {}
    }
    let (Some(then), Some(now)) = (at(secs, zone), at(now, zone)) else {
        return String::new();
    };
    let form = if then.year() == now.year() {
        "%-d %b"
    } else {
        "%b %Y"
    };
    then.strftime(form).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn days_are_named_from_today() {
        let today = date(2026, 3, 2);
        for (day, name) in [
            (date(2026, 3, 2), "Today"),
            (date(2026, 3, 1), "Yesterday"),
            (date(2026, 2, 24), "Tuesday"),
            (date(2026, 2, 23), "Monday 23 February"),
            (date(2025, 12, 31), "31 December 2025"),
            // The clock of the computer was wrong for a while.
            (date(2026, 3, 9), "Monday 9 March"),
        ] {
            assert_eq!(day_name(day, today), name);
        }
    }

    #[test]
    fn the_list_says_how_long_ago_in_a_few_letters() {
        // 2 March 2026, 12:00 UTC.
        let now = 1_772_452_800;
        let day = 86_400;
        for (ago, text) in [
            (-30, "now"),
            (59, "now"),
            (60, "1m"),
            (7200, "2h"),
            (6 * day, "6d"),
            (7 * day, "23 Feb"),
            (100 * day, "Nov 2025"),
        ] {
            assert_eq!(short_in(now - ago, now, &TimeZone::UTC), text);
        }
    }
}
