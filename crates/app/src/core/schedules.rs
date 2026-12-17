//! A schedule's timing in words (`spec/design/core-screens.md`, timings): "Weekdays at 7:00",
//! "Every day at 9:00", "Saturdays at 10:00", "Every 2 hours", as a line ends or begins it.

use overcoil_protocol::scheduling::{Timing, Weekday};

use super::strings;

// Parts of a line.

// Timing words (`spec/design/core-screens.md`, schedules: "Weekdays at 7:00", "Monday to
// Friday, 7:00 Belgrade time").

/// A local time of day without its leading zero: "07:00" is "7:00".
fn clock(time: &str) -> &str {
    match time.strip_prefix('0') {
        Some(rest) if rest.len() >= 4 => rest,
        _ => time,
    }
}

fn times_text(times: &[String]) -> String {
    let times: Vec<&str> = times.iter().map(|time| clock(time)).collect();
    strings::joined(&times)
}

pub(crate) const fn weekday_name(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => strings::MONDAY,
        Weekday::Tuesday => strings::TUESDAY,
        Weekday::Wednesday => strings::WEDNESDAY,
        Weekday::Thursday => strings::THURSDAY,
        Weekday::Friday => strings::FRIDAY,
        Weekday::Saturday => strings::SATURDAY,
        Weekday::Sunday => strings::SUNDAY,
    }
}

pub(crate) const WEEK: [Weekday; 7] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
    Weekday::Saturday,
    Weekday::Sunday,
];

/// The days of a weekly timing in the week's order, each once.
fn week_days(days: &[Weekday]) -> Vec<Weekday> {
    WEEK.into_iter().filter(|day| days.contains(day)).collect()
}

fn is_weekdays(days: &[Weekday]) -> bool {
    days == &WEEK[..5]
}

fn is_weekends(days: &[Weekday]) -> bool {
    days == &WEEK[5..]
}

/// The once timing's local date and time of day.
fn once_parts(local: &str) -> (&str, &str) {
    let (date, rest) = local.split_once('T').unwrap_or((local, ""));
    let time = rest.get(..5).unwrap_or(rest);
    (date, clock(time))
}

/// A timing in the one set of words every screen names it in (`spec/design/core-screens.md`,
/// timings): "Weekdays at 7:00", "Every day at 9:00", "Saturdays at 10:00", "Every 2 hours".
pub fn timing_words(timing: &Timing) -> String {
    match timing {
        Timing::Once { local, .. } => {
            let (date, time) = once_parts(local);
            strings::timing_once(date, time)
        }
        Timing::Interval { every_seconds, .. } => strings::timing_every(*every_seconds),
        Timing::Daily { times, .. } => format!(
            "{}{}{}",
            strings::TIMING_DAILY,
            strings::TIMING_AT,
            times_text(times)
        ),
        Timing::Weekly { days, times, .. } => {
            let days = week_days(days);
            let named = if days.len() == WEEK.len() {
                strings::TIMING_DAILY.to_owned()
            } else if is_weekdays(&days) {
                strings::TIMING_WEEKDAYS.to_owned()
            } else if is_weekends(&days) {
                strings::TIMING_WEEKENDS.to_owned()
            } else {
                let plural: Vec<String> = days
                    .iter()
                    .map(|day| format!("{}s", weekday_name(*day)))
                    .collect();
                let plural: Vec<&str> = plural.iter().map(String::as_str).collect();
                strings::joined(&plural)
            };
            format!("{named}{}{}", strings::TIMING_AT, times_text(times))
        }
    }
}

/// A timing inside a line or a sentence: its first word in lower case, except a weekday's name
/// ("every day at 9:00", "weekdays at 7:00", "Saturdays at 10:00").
pub(crate) fn timing_in_line(timing: &Timing) -> String {
    let listed = timing_words(timing);
    match timing {
        Timing::Weekly { days, .. } => {
            let days = week_days(days);
            if days.len() < WEEK.len() && !is_weekdays(&days) && !is_weekends(&days) {
                listed
            } else {
                lowercase_first(&listed)
            }
        }
        _ => lowercase_first(&listed),
    }
}

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

// What the schedule saves.

// The command a schedule runs.

// What a schedule needs, and the decisions it offers.
