//! Reading and printing times and durations the way the Python version does.

use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

/// Reads a duration such as `30m`, `1h22m`, `1.5 hours` or `1:30:00`, in seconds.
///
/// A bare number is refused, because it doesn't say which unit was meant.
pub fn parse_duration(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.contains(':') {
        let parts: Vec<i64> = text
            .split(':')
            .map(|part| part.parse::<u32>().ok().map(i64::from))
            .collect::<Option<_>>()?;
        let [hours, minutes, seconds] = parts[..] else {
            return None;
        };
        return Some(hours * 3600 + minutes * 60 + seconds);
    }

    let mut rest = text;
    let mut total = 0.0;
    while !rest.is_empty() {
        let (number, after) = split_where(rest, |c| !c.is_ascii_digit() && c != '.');
        let (unit, after) = split_where(after.trim_start(), |c| !c.is_ascii_alphabetic());
        total += number.parse::<f64>().ok()? * unit_seconds(unit)?;
        rest = after.trim_start();
    }
    (!text.is_empty()).then_some(total.round() as i64)
}

fn split_where(text: &str, stop: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(stop).unwrap_or(text.len()))
}

fn unit_seconds(unit: &str) -> Option<f64> {
    if unit == "M" {
        return None; // months or minutes?
    }
    Some(match unit.to_ascii_lowercase().as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
        "d" | "day" | "days" => 86400.0,
        "w" | "week" | "weeks" => 604800.0,
        _ => return None,
    })
}

/// Prints a duration the way pandas does: `4 days 19:28:18`
pub fn format_duration(seconds: i64) -> String {
    let days = seconds.div_euclid(86400);
    let rest = seconds.rem_euclid(86400);
    let sign = if days < 0 { "+" } else { "" };
    format!(
        "{days} days {sign}{:02}:{:02}:{:02}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Reads a date from the settings. Without an offset it is local time, and
/// without a time of day it is the start of that day.
pub fn parse_date(text: &str, tz: &TimeZone) -> Option<Timestamp> {
    const DATES: [&str; 8] = [
        "%Y-%m-%d",
        "%Y/%m/%d",
        "%m/%d/%Y",
        "%B %d, %Y",
        "%B %d %Y",
        "%b %d, %Y",
        "%d %B %Y",
        "%d %b %Y",
    ];
    const TIMES: [&str; 2] = ["%H:%M:%S", "%H:%M"];

    let text = text.trim();
    if let Ok(timestamp) = text.parse::<Timestamp>() {
        return Some(timestamp);
    }
    let local = text.parse::<DateTime>().ok().or_else(|| {
        DATES.iter().find_map(|date| {
            let midnight = Date::strptime(date, text).ok().map(DateTime::from);
            midnight.or_else(|| {
                TIMES
                    .iter()
                    .find_map(|time| DateTime::strptime(format!("{date} {time}"), text).ok())
            })
        })
    })?;
    Some(local.to_zoned_datetime(tz.clone()).ok()?.timestamp())
}

/// A commit's time, in the given time zone
pub fn zoned(seconds: i64, tz: &TimeZone) -> ZonedDateTime {
    Timestamp::from_second(seconds)
        .unwrap_or_default()
        .to_zoned_datetime(tz.clone())
}

pub fn format_time(seconds: i64, tz: &TimeZone) -> String {
    zoned(seconds, tz)
        .strftime("%Y-%m-%d %H:%M:%S%:z")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_seen_in_commit_messages() {
        for (text, seconds) in [
            ("30m", 1800),
            ("1hr", 3600),
            ("1h22m", 4920),
            ("48h40m", 175_200),
            ("1.5h", 5400),
            ("2 hours 5 min", 7500),
            ("1:30:00", 5400),
        ] {
            assert_eq!(parse_duration(text), Some(seconds), "{text}");
        }
        for text in ["", "30", "m", "shirt", "30x", "1:30", "3M", "-5m", "1..2h"] {
            assert_eq!(parse_duration(text), None, "{text}");
        }
    }

    #[test]
    fn durations_print_like_pandas() {
        assert_eq!(format_duration(415_698), "4 days 19:28:18");
        assert_eq!(format_duration(0), "0 days 00:00:00");
        assert_eq!(format_duration(-600), "-1 days +23:50:00");
    }

    #[test]
    fn dates_people_type() {
        let expected = "2020-01-02T00:00:00Z".parse().unwrap();
        for text in [
            "2020-01-02",
            "2020-1-2",
            "Jan 2, 2020",
            "January 2, 2020",
            "2 Jan 2020",
            "1/2/2020",
            "2020-01-02 00:00",
            "2020-01-02 00:00:00",
            "2020-01-02T00:00:00Z",
            "2020-01-02T01:00:00+01:00",
        ] {
            assert_eq!(parse_date(text, &TimeZone::UTC), Some(expected), "{text}");
        }
        assert_eq!(parse_date("last week", &TimeZone::UTC), None);
    }

    #[test]
    fn dates_are_local() {
        let tz = TimeZone::get("America/New_York").unwrap();
        let summer = parse_date("2020-07-01", &tz).unwrap();
        assert_eq!(summer, "2020-07-01T04:00:00Z".parse().unwrap());
    }
}
