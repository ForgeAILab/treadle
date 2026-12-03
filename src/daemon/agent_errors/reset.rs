use std::ffi::CString;
use std::sync::OnceLock;

#[derive(Clone, Copy)]
enum Zone {
    Local,
    Offset(i32),
}

pub(super) fn at(line: &str, now: u64) -> Option<u64> {
    static RESET: OnceLock<regex::Regex> = OnceLock::new();
    static ORDINAL: OnceLock<regex::Regex> = OnceLock::new();
    static ZONE: OnceLock<regex::Regex> = OnceLock::new();
    static ISO: OnceLock<regex::Regex> = OnceLock::new();
    let capture = RESET
        .get_or_init(|| regex::Regex::new(r"(?i)(?:resets?|try again at)\s+(.+)").unwrap())
        .captures(line)?;
    let text = ORDINAL
        .get_or_init(|| regex::Regex::new(r"(?i)(\d)(?:st|nd|rd|th)\b").unwrap())
        .replace_all(&capture[1], "$1");
    let text = text.trim().trim_end_matches(['.', ')']);
    if let Some(iso) = ISO
        .get_or_init(|| {
            regex::Regex::new(r"^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2}(?::\d{2})?)(Z|[+-]\d{2}:?\d{2})$")
                .unwrap()
        })
        .captures(text)
    {
        return parse(
            &format!("{} {}", &iso[1], &iso[2]),
            Zone::Offset(offset(&iso[3])?),
            now,
        );
    }
    let zone = ZONE.get_or_init(|| regex::Regex::new(r"(?i)\s+\(?(UTC(?:[+-]\d{1,2}(?::?\d{2})?)?|GMT(?:[+-]\d{1,2}(?::?\d{2})?)?|[+-]\d{2}:?\d{2}|[A-Za-z_]+/[A-Za-z_]+(?:/[A-Za-z_]+)?)$").unwrap()).captures(text);
    let (text, zone) = match zone {
        Some(capture) => {
            let zone = if capture[1].contains('/') {
                if !is_local_zone(&capture[1]) {
                    return None;
                }
                Zone::Local
            } else {
                Zone::Offset(offset(&capture[1])?)
            };
            (text[..capture.get(0)?.start()].trim(), zone)
        }
        None => (text, Zone::Local),
    };
    parse(text, zone, now)
}

fn offset(text: &str) -> Option<i32> {
    let text = text.to_uppercase();
    let text = text
        .strip_prefix("UTC")
        .or_else(|| text.strip_prefix("GMT"))
        .unwrap_or(&text);
    if text.is_empty() || text == "Z" {
        return Some(0);
    }
    let sign = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits = text[1..].replace(':', "");
    let (hours, minutes) = if digits.len() > 2 {
        let split = digits.len() - 2;
        (
            digits[..split].parse::<i32>().ok()?,
            digits[split..].parse::<i32>().ok()?,
        )
    } else {
        (digits.parse::<i32>().ok()?, 0)
    };
    (hours <= 23 && minutes <= 59).then_some(sign * (hours * 3600 + minutes * 60))
}

fn local_zone() -> Option<String> {
    if let Ok(zone) = std::env::var("TZ") {
        let zone = zone.trim_start_matches(':');
        if !zone.is_empty() {
            return Some(zone.split("zoneinfo/").last()?.to_owned());
        }
    }
    let path = std::fs::canonicalize("/etc/localtime").ok()?;
    Some(path.to_str()?.split_once("zoneinfo/")?.1.to_owned())
}

fn is_local_zone(zone: &str) -> bool {
    local_zone().as_deref() == Some(zone)
}

fn calendar(seconds: i64, zone: Zone) -> Option<libc::tm> {
    let seconds: libc::time_t = seconds
        .checked_add(match zone {
            Zone::Local => 0,
            Zone::Offset(offset) => i64::from(offset),
        })?
        .try_into()
        .ok()?;
    let mut date = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // Both functions initialize the supplied tm and report out-of-range input with null.
    let result = unsafe {
        match zone {
            Zone::Local => libc::localtime_r(&seconds, date.as_mut_ptr()),
            Zone::Offset(_) => libc::gmtime_r(&seconds, date.as_mut_ptr()),
        }
    };
    if result.is_null() {
        None
    } else {
        Some(unsafe { date.assume_init() })
    }
}

fn parsed(text: &str, format: &str, mut date: libc::tm) -> Option<libc::tm> {
    let text = CString::new(text).ok()?;
    let format = CString::new(format).ok()?;
    let end = unsafe { libc::strptime(text.as_ptr(), format.as_ptr(), &mut date) };
    (!end.is_null() && unsafe { *end == 0 }).then_some(date)
}

fn convert(mut date: libc::tm, zone: Zone) -> Option<u64> {
    let seconds = match zone {
        Zone::Offset(offset) => {
            unsafe { libc::timegm(&mut date) }.checked_sub(i64::from(offset))?
        }
        Zone::Local => {
            date.tm_isdst = -1;
            let mut seconds = unsafe { libc::mktime(&mut date) };
            // A repeated DST hour has two valid instants. Prefer the later one.
            for daylight in [0, 1] {
                let mut alternative = date;
                alternative.tm_isdst = daylight;
                let candidate = unsafe { libc::mktime(&mut alternative) };
                if alternative.tm_year == date.tm_year
                    && alternative.tm_yday == date.tm_yday
                    && alternative.tm_hour == date.tm_hour
                    && alternative.tm_min == date.tm_min
                {
                    seconds = seconds.max(candidate);
                }
            }
            seconds
        }
    };
    u64::try_from(seconds).ok()?.checked_mul(1000)
}

fn parse(text: &str, zone: Zone, now: u64) -> Option<u64> {
    let mut date = calendar((now / 1000).try_into().ok()?, zone)?;
    date.tm_hour = 0;
    date.tm_min = 0;
    date.tm_sec = 0;
    for format in [
        "%b %d, %Y %I:%M %p",
        "%B %d, %Y %I:%M %p",
        "%I:%M %p on %b %d, %Y",
        "%I:%M %p on %B %d, %Y",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Some(date) = parsed(text, format, date) {
            return convert(date, zone);
        }
    }
    let mut text = text;
    let mut weekly = false;
    if let Some((day, time)) = text.split_once(' ')
        && let Some(day) = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"]
            .iter()
            .position(|prefix| day.to_lowercase().starts_with(prefix))
    {
        date.tm_mday += (day as i32 - date.tm_wday + 7) % 7;
        text = time;
        weekly = true;
    }
    let mut date = ["%I:%M%p", "%I%p", "%I:%M %p", "%I %p", "%H:%M"]
        .iter()
        .find_map(|format| parsed(text, format, date))?;
    let mut at = convert(date, zone)?;
    // Keep the current minute; the scheduler adds one minute after the reset.
    if at.saturating_add(60_000) <= now {
        date.tm_mday += if weekly { 7 } else { 1 };
        at = convert(date, zone)?;
    }
    Some(at)
}

pub(super) fn format_local(at: u64) -> String {
    let Some(date) = i64::try_from(at / 1000)
        .ok()
        .and_then(|seconds| calendar(seconds, Zone::Local))
    else {
        return at.to_string();
    };
    let mut buffer = [0u8; 80];
    let length = unsafe {
        libc::strftime(
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            c"%Y-%m-%d %H:%M:%S %Z".as_ptr(),
            &date,
        )
    };
    if length == 0 {
        at.to_string()
    } else {
        String::from_utf8_lossy(&buffer[..length]).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(year: i32, month: i32, day: i32, hour: i32, minute: i32) -> u64 {
        let mut date: libc::tm = unsafe { std::mem::zeroed() };
        date.tm_year = year - 1900;
        date.tm_mon = month - 1;
        date.tm_mday = day;
        date.tm_hour = hour;
        date.tm_min = minute;
        unsafe { libc::timegm(&mut date) as u64 * 1000 }
    }

    #[test]
    fn fixed_offset_reset_fixtures() {
        let now = utc(2026, 11, 2, 20, 0);
        for (line, expected) in [
            (
                "usage limit. Try again at Nov 3rd, 2026 5:00 PM UTC.",
                utc(2026, 11, 3, 17, 0),
            ),
            (
                "usage limit. Try again at 5:00 PM on Nov 3, 2026 UTC.",
                utc(2026, 11, 3, 17, 0),
            ),
            (
                "usage limit resets 2026-11-03 17:00 GMT",
                utc(2026, 11, 3, 17, 0),
            ),
            (
                "usage limit resets 2026-11-03T17:00:00+02:00",
                utc(2026, 11, 3, 15, 0),
            ),
            ("usage limit resets 5:00pm +0200", utc(2026, 11, 3, 15, 0)),
            ("usage limit resets 5pm UTC+2", utc(2026, 11, 3, 15, 0)),
            ("usage limit resets 5pm GMT-5", utc(2026, 11, 2, 22, 0)),
            ("usage limit resets Tue 12:00am UTC", utc(2026, 11, 3, 0, 0)),
        ] {
            assert_eq!(at(line, now), Some(expected), "{line}");
        }
        assert_eq!(at("Usage limit. Try again later.", now), None);
        assert_eq!(at("resets not a clock", now), None);
        assert_eq!(at("resets 5pm UTC+25", now), None);
    }

    #[test]
    fn local_wall_clock_reset_uses_the_next_occurrence() {
        let now = utc(2026, 11, 2, 20, 0);
        let reset = at("usage limit resets 5pm", now).unwrap();
        assert!(reset + 60_000 > now && reset - now < 26 * 3_600_000);
        let date = calendar((reset / 1000) as i64, Zone::Local).unwrap();
        assert_eq!((date.tm_hour, date.tm_min), (17, 0));
        if let Some(zone) = local_zone() {
            assert_eq!(
                at(&format!("usage limit resets 5pm ({zone})"), now),
                Some(reset)
            );
        }
        assert!(format_local(reset).contains("17:00:00"));
    }

    #[test]
    fn other_named_zone_falls_back_to_busy_waits() {
        let other = if is_local_zone("America/Toronto") {
            "Asia/Tokyo"
        } else {
            "America/Toronto"
        };
        assert_eq!(
            at(
                &format!("usage limit resets 5pm ({other})"),
                utc(2026, 11, 2, 20, 0)
            ),
            None
        );
    }
}
