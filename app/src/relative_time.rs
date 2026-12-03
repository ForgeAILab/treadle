use chrono::{Datelike, Local, TimeZone};

pub fn absolute_time(at: Option<u64>) -> String {
    at.and_then(|at| i64::try_from(at).ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S %Z")
                .to_string()
        })
        .unwrap_or_else(|| "Settled time unavailable".into())
}

pub fn relative(at: Option<u64>, now: u64) -> String {
    in_timezone(at, now, &Local)
}

fn in_timezone(at: Option<u64>, now: u64, timezone: &impl TimeZone) -> String {
    let Some(at) = at else {
        return "—".into();
    };
    let seconds = now.saturating_sub(at) / 1000;
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        86400..2_592_000 => format!("{}d ago", seconds / 86400),
        _ => {
            let date = |ms| {
                i64::try_from(ms)
                    .ok()
                    .and_then(|ms| timezone.timestamp_millis_opt(ms).single())
            };
            let (Some(at), Some(now)) = (date(at), date(now)) else {
                return "—".into();
            };
            let month = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ][at.month0() as usize];
            if at.year() == now.year() {
                format!("{month} {}", at.day())
            } else {
                format!("{month} {}, {}", at.day(), at.year())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};

    fn timestamp(value: &str) -> u64 {
        chrono::DateTime::parse_from_rfc3339(value)
            .unwrap()
            .timestamp_millis() as u64
    }

    #[test]
    fn relative_time_rolls_up_at_each_boundary() {
        for (elapsed, expected) in [
            (0, "just now"),
            (59_999, "just now"),
            (60_000, "1m ago"),
            (720_000, "12m ago"),
            (3_599_999, "59m ago"),
            (3_600_000, "1h ago"),
            (10_800_000, "3h ago"),
            (86_399_999, "23h ago"),
            (86_400_000, "1d ago"),
            (172_800_000, "2d ago"),
            (2_591_999_999, "29d ago"),
        ] {
            assert_eq!(relative(Some(0), elapsed), expected);
        }
        assert_eq!(relative(None, 1000), "—");
        assert_eq!(relative(Some(2000), 1000), "just now");
    }

    #[test]
    fn thirty_days_becomes_a_local_date_with_a_year_only_when_needed() {
        let at = timestamp("2026-10-02T12:00:00Z");
        assert_eq!(in_timezone(Some(at), at + 2_592_000_000, &Utc), "Oct 2");
        let now = timestamp("2026-11-02T12:00:00Z");
        assert_eq!(in_timezone(Some(at), now, &Utc), "Oct 2");
        let previous = timestamp("2025-10-02T12:00:00Z");
        assert_eq!(in_timezone(Some(previous), now, &Utc), "Oct 2, 2025");
        let west = FixedOffset::west_opt(5 * 3600).unwrap();
        let midnight = timestamp("2026-01-01T02:00:00Z");
        assert_eq!(in_timezone(Some(midnight), now, &west), "Dec 31, 2025");
        assert_eq!(relative(Some(0), u64::MAX), "—");
    }
}
