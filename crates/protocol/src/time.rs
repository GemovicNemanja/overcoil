//! The protocol's times: RFC 3339 UTC strings with a `Z` suffix and at most millisecond
//! precision (`spec/protocol/transport.md`), converted to and from Unix milliseconds, which is
//! how the store keeps an instant and how a clock reports one.

use crate::Time;

/// The protocol's time string for a Unix millisecond instant: UTC with a `Z` suffix, and a
/// fraction only when the instant has one, since the string carries at most millisecond precision.
pub fn to_time(ms: i64) -> Time {
    let seconds = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let second_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = second_of_day / 3600;
    let minute = second_of_day % 3600 / 60;
    let second = second_of_day % 60;
    if millis == 0 {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
    } else {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
    }
}

/// The time zone a zoneinfo path names, an IANA name: what follows its last `zoneinfo/`. The
/// Mac's zone is where `/etc/localtime`, the link System Settings keeps, points, and the app and
/// the runtime both read it this way, so a schedule's zone and the runtime's local day agree.
pub fn zone_of_link(target: &str) -> Option<String> {
    let (_, zone) = target.rsplit_once("zoneinfo/")?;
    let valid = !zone.is_empty()
        && zone
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    valid.then(|| zone.to_owned())
}

/// The Unix millisecond instant of a protocol time string: RFC 3339 UTC with a `Z` suffix and at
/// most three fraction digits, as `spec/protocol/transport.md` fixes it. Anything else is none.
pub fn parse_time(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes.last() != Some(&b'Z') {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = bytes.get(range)?;
        if slice.is_empty() || !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse().ok()
    };
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (hour, minute, second) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    let fraction = &bytes[19..bytes.len() - 1];
    let millis = match fraction {
        [] => 0,
        [b'.', rest @ ..] if (1..=3).contains(&rest.len()) => {
            let value = digits(20..20 + rest.len())?;
            value * 10_i64.pow(3 - rest.len() as u32)
        }
        _ => return None,
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if civil_from_days(days) != (year, month, day) {
        return None;
    }
    Some(((days * 86_400 + hour * 3600 + minute * 60 + second) * 1000) + millis)
}

/// The day count from 1970-01-01 of a proleptic Gregorian date, the inverse of
/// [`civil_from_days`].
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The proleptic Gregorian date of a day count from 1970-01-01, by the era arithmetic in Howard
/// Hinnant's date algorithms, which needs no table of month lengths.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::{parse_time, to_time, zone_of_link};

    /// The Mac's zone is read from where its link points inside a zoneinfo folder.
    #[test]
    fn the_macs_zone_is_where_its_link_points() {
        assert_eq!(
            zone_of_link("/var/db/timezone/zoneinfo/Europe/Belgrade").as_deref(),
            Some("Europe/Belgrade")
        );
        assert_eq!(
            zone_of_link("/usr/share/zoneinfo/UTC").as_deref(),
            Some("UTC")
        );
        for wrong in [
            "/etc/localtime",
            "/usr/share/zoneinfo/",
            "/x/zoneinfo/../etc",
        ] {
            assert_eq!(zone_of_link(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn writes_the_protocol_form() {
        assert_eq!(to_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(to_time(1), "1970-01-01T00:00:00.001Z");
        assert_eq!(to_time(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(to_time(951_782_400_000), "2000-02-29T00:00:00Z");
        assert_eq!(to_time(1_772_442_240_000), "2026-03-02T09:04:00Z");
        assert_eq!(to_time(4_102_444_799_500), "2099-12-31T23:59:59.500Z");
    }

    #[test]
    fn parses_what_it_writes_and_refuses_the_rest() {
        for ms in [
            0,
            1,
            -1,
            951_782_400_000,
            1_772_442_240_000,
            4_102_444_799_500,
        ] {
            assert_eq!(parse_time(&to_time(ms)), Some(ms));
        }
        assert_eq!(parse_time("2026-03-02T11:02:00Z"), Some(1_772_449_320_000));
        assert_eq!(
            parse_time("2026-03-02T11:02:00.5Z"),
            Some(1_772_449_320_500)
        );
        assert_eq!(parse_time("2026-03-02T11:02:00.5000Z"), None);
        assert_eq!(parse_time("2026-03-02T11:02:00"), None);
        assert_eq!(parse_time("2026-03-02T11:02:00+00:00"), None);
        assert_eq!(parse_time("2026-02-30T00:00:00Z"), None);
        assert_eq!(parse_time("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_time("garbage"), None);
    }
}
