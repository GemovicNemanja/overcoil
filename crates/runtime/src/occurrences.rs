//! Due instants: the time rules of `spec/scheduling/occurrences.md`, and the proposal rules of
//! `spec/scheduling/schedules.md` that a timing has to satisfy.
//!
//! A due instant is a UTC instant in Unix milliseconds on a whole second, derived from a timing
//! by the rules of the schedule's own time zone, read from the system's tz database when the
//! scheduler evaluates. Calendar times resolve in that zone and never in the Mac's; a local time
//! in a gap has no occurrence; a local time in a fold is due once, at its earlier instant; an
//! interval counts elapsed seconds from its anchor.

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time, Weekday as CivilWeekday};
use jiff::tz::{AmbiguousOffset, Offset, TimeZone};
use serde_json::{Map, Value};

use overcoil_protocol::scheduling::{
    Missed, Overlap, Proposal, SCHEDULE_VERSION, SavedInputs, SavedValue, Timing, Weekday,
};

/// How late an occurrence may be and still count as on time (`spec/scheduling/missed-runs.md`).
pub const GRACE_MS: i64 = 60_000;

/// The longest the scheduler waits before evaluating again when nothing else wakes it
/// (decision 0001).
pub const WAIT_CAP_MS: i64 = 3_600_000;

/// The bounds of an interval and of a maximum lateness: longer than the grace period, at most
/// 366 days (`spec/scheduling/schedule.schema.json`, `duration_seconds`).
const DURATION_SECONDS: std::ops::RangeInclusive<u64> = 61..=31_622_400;

/// How many local times a calendar timing may list (`times`).
const MAX_TIMES: usize = 24;

/// How a local time resolves in a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// The local time happens once, at this instant.
    Due(i64),
    /// The local time falls in a gap: it has no occurrence. `nominal` is where it would sit with
    /// the offset in force before the gap, which only orders it among the other local times.
    Nonexistent { nominal: i64 },
    /// The local time happens twice: it is due at the earlier instant.
    Fold { chosen: i64, not_chosen: i64 },
}

impl Resolution {
    /// The due instant, when the local time has one.
    pub fn due(self) -> Option<i64> {
        match self {
            Self::Due(at) | Self::Fold { chosen: at, .. } => Some(at),
            Self::Nonexistent { .. } => None,
        }
    }

    /// Where the local time sits on the timeline.
    fn position(self) -> i64 {
        match self {
            Self::Due(at) | Self::Fold { chosen: at, .. } | Self::Nonexistent { nominal: at } => at,
        }
    }
}

/// One local time of a timing, with how it resolves.
#[derive(Debug, Clone)]
pub struct Slot {
    pub local: DateTime,
    pub resolution: Resolution,
}

/// The due instants of a window: the first, the last, the one before the last, and how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub first: i64,
    pub last: i64,
    pub previous: Option<i64>,
    pub count: u64,
}

impl Summary {
    fn push(summary: &mut Option<Self>, at: i64) {
        *summary = Some(match *summary {
            None => Self {
                first: at,
                last: at,
                previous: None,
                count: 1,
            },
            Some(earlier) => Self {
                first: earlier.first,
                last: at,
                previous: Some(earlier.last),
                count: earlier.count + 1,
            },
        });
    }
}

/// Why a timing could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimingError {
    /// The JSON Pointer of the member at fault, relative to the proposal.
    pub field: String,
    pub message: String,
}

impl std::fmt::Display for TimingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

impl std::error::Error for TimingError {}

fn timing_error(field: &str, message: impl Into<String>) -> TimingError {
    TimingError {
        field: field.to_owned(),
        message: message.into(),
    }
}

/// A timing ready to produce due instants.
#[derive(Debug, Clone)]
pub struct Recurrence {
    kind: Kind,
}

#[derive(Debug, Clone)]
enum Kind {
    Once {
        local: DateTime,
        zone: TimeZone,
    },
    Interval {
        anchor: i64,
        every: i64,
    },
    Calendar {
        days: Option<Vec<CivilWeekday>>,
        times: Vec<Time>,
        zone: TimeZone,
    },
}

/// A zone the tz database knows, or the refusal naming the member.
pub fn zone(name: &str) -> Result<TimeZone, TimingError> {
    TimeZone::get(name).map_err(|_| {
        timing_error(
            "/timing/time_zone",
            format!("{name} is not a time zone this Mac\u{2019}s tz database knows."),
        )
    })
}

fn weekday(day: Weekday) -> CivilWeekday {
    match day {
        Weekday::Monday => CivilWeekday::Monday,
        Weekday::Tuesday => CivilWeekday::Tuesday,
        Weekday::Wednesday => CivilWeekday::Wednesday,
        Weekday::Thursday => CivilWeekday::Thursday,
        Weekday::Friday => CivilWeekday::Friday,
        Weekday::Saturday => CivilWeekday::Saturday,
        Weekday::Sunday => CivilWeekday::Sunday,
    }
}

fn clock_times(times: &[String]) -> Result<Vec<Time>, TimingError> {
    let mut parsed = Vec::with_capacity(times.len());
    for (index, text) in times.iter().enumerate() {
        let field = format!("/timing/times/{index}");
        if !is_clock_time(text) {
            return Err(timing_error(&field, "A time of day is HH:MM."));
        }
        let time: Time = text
            .parse()
            .map_err(|_| timing_error(&field, "A time of day is HH:MM."))?;
        parsed.push(time);
    }
    parsed.sort();
    Ok(parsed)
}

/// Whether text is an instant on a whole second, `YYYY-MM-DDTHH:MM:SSZ`.
fn is_instant(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 20 && bytes[19] == b'Z' && text.get(..19).is_some_and(is_local_date_time)
}

/// Whether text is a local date and time with no offset, `YYYY-MM-DDTHH:MM:SS`.
fn is_local_date_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    bytes.len() == 19
        && digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b'T'
        && is_clock_time_bytes(&bytes[11..16])
        && bytes[16] == b':'
        && digits(17..19)
        && bytes[17] <= b'5'
}

/// Whether text is a time of day to the minute, `HH:MM`, `00:00` to `23:59`.
fn is_clock_time(text: &str) -> bool {
    is_clock_time_bytes(text.as_bytes())
}

/// [`is_clock_time`] over bytes, so a caller can test part of a longer text without cutting it
/// at a byte that is not a character boundary.
fn is_clock_time_bytes(bytes: &[u8]) -> bool {
    bytes.len() == 5
        && bytes[..2].iter().all(u8::is_ascii_digit)
        && bytes[2] == b':'
        && bytes[3..].iter().all(u8::is_ascii_digit)
        && (bytes[0] < b'2' || (bytes[0] == b'2' && bytes[1] <= b'3'))
        && bytes[3] <= b'5'
}

/// Parses an instant on a whole second into Unix milliseconds.
pub fn parse_instant(text: &str) -> Option<i64> {
    if !is_instant(text) {
        return None;
    }
    text.parse::<Timestamp>().ok().map(|at| at.as_millisecond())
}

impl Recurrence {
    /// Reads a timing, with the zone looked up in the tz database now.
    pub fn new(timing: &Timing) -> Result<Self, TimingError> {
        let kind = match timing {
            Timing::Once { local, time_zone } => {
                if !is_local_date_time(local) {
                    return Err(timing_error(
                        "/timing/local",
                        "A local date and time is YYYY-MM-DDTHH:MM:SS.",
                    ));
                }
                let parsed: DateTime = local.parse().map_err(|_| {
                    timing_error("/timing/local", format!("{local} is not a calendar date."))
                })?;
                Kind::Once {
                    local: parsed,
                    zone: zone(time_zone)?,
                }
            }
            Timing::Interval {
                anchor,
                every_seconds,
            } => {
                let anchor = parse_instant(anchor).ok_or_else(|| {
                    timing_error(
                        "/timing/anchor",
                        "The anchor is a UTC instant on a whole second.",
                    )
                })?;
                if !DURATION_SECONDS.contains(every_seconds) {
                    return Err(timing_error(
                        "/timing/every_seconds",
                        "An interval is longer than 60 seconds and at most 366 days.",
                    ));
                }
                let every = i64::try_from(*every_seconds).unwrap_or(i64::MAX) * 1000;
                Kind::Interval { anchor, every }
            }
            Timing::Daily { times, time_zone } => {
                check_times(times)?;
                Kind::Calendar {
                    days: None,
                    times: clock_times(times)?,
                    zone: zone(time_zone)?,
                }
            }
            Timing::Weekly {
                days,
                times,
                time_zone,
            } => {
                if days.is_empty() || days.len() > 7 || !unique(days) {
                    return Err(timing_error(
                        "/timing/days",
                        "Days are one to seven weekdays, each listed once.",
                    ));
                }
                check_times(times)?;
                Kind::Calendar {
                    days: Some(days.iter().copied().map(weekday).collect()),
                    times: clock_times(times)?,
                    zone: zone(time_zone)?,
                }
            }
        };
        Ok(Self { kind })
    }

    /// The first due instant after `after`, or none when the timing has no more.
    pub fn next_after(&self, after: i64) -> Option<i64> {
        match &self.kind {
            Kind::Once { local, zone } => resolve(zone, *local)?.due().filter(|at| *at > after),
            Kind::Interval { anchor, every } => Some(interval_next(*anchor, *every, after)),
            Kind::Calendar { zone, .. } => {
                let mut date = local_date(zone, after)?.yesterday().ok()?;
                // A calendar timing has at least one due instant in any eight days, unless every
                // listed time sits in a gap; a gap never spans a year.
                for _ in 0..400 {
                    for slot in self.slots_on(date) {
                        if let Some(at) = slot.resolution.due().filter(|at| *at > after) {
                            return Some(at);
                        }
                    }
                    date = date.tomorrow().ok()?;
                }
                None
            }
        }
    }

    /// The due instants in `(after, until]`, summarized without holding them all: an outage of
    /// years with a short interval is one summary, not a list.
    pub fn summary(&self, after: i64, until: i64) -> Option<Summary> {
        if until <= after {
            return None;
        }
        match &self.kind {
            Kind::Interval { anchor, every } => {
                let first = interval_next(*anchor, *every, after);
                if first > until {
                    return None;
                }
                let count = (until - first) / every + 1;
                let last = first + (count - 1) * every;
                Some(Summary {
                    first,
                    last,
                    previous: (count > 1).then_some(last - every),
                    count: u64::try_from(count).unwrap_or(0),
                })
            }
            Kind::Once { .. } => {
                let mut summary = None;
                if let Some(at) = self.next_after(after).filter(|at| *at <= until) {
                    Summary::push(&mut summary, at);
                }
                summary
            }
            Kind::Calendar { zone, .. } => {
                let mut summary = None;
                let mut date = local_date(zone, after)?.yesterday().ok()?;
                let end = local_date(zone, until)?.tomorrow().ok()?;
                while date <= end {
                    for slot in self.slots_on(date) {
                        if let Some(at) = slot
                            .resolution
                            .due()
                            .filter(|at| *at > after && *at <= until)
                        {
                            Summary::push(&mut summary, at);
                        }
                    }
                    date = date.tomorrow().ok()?;
                }
                summary
            }
        }
    }

    /// Every local time in `(after, until]` with how it resolves, in timeline order. For a
    /// window a person reads, such as a conformance fixture's; the scheduler uses
    /// [`Self::summary`].
    pub fn slots(&self, after: i64, until: i64) -> Vec<Slot> {
        let inside = |at: i64| at > after && at <= until;
        let mut slots = Vec::new();
        match &self.kind {
            Kind::Once { local, zone } => {
                if let Some(resolution) = resolve(zone, *local)
                    && inside(resolution.position())
                {
                    slots.push(Slot {
                        local: *local,
                        resolution,
                    });
                }
            }
            Kind::Interval { anchor, every } => {
                let mut at = interval_next(*anchor, *every, after);
                while at <= until {
                    if let Ok(timestamp) = Timestamp::from_millisecond(at) {
                        slots.push(Slot {
                            local: TimeZone::UTC.to_datetime(timestamp),
                            resolution: Resolution::Due(at),
                        });
                    }
                    at += every;
                }
            }
            Kind::Calendar { zone, .. } => {
                let (Some(start), Some(end)) = (local_date(zone, after), local_date(zone, until))
                else {
                    return slots;
                };
                let (Ok(mut date), Ok(end)) = (start.yesterday(), end.tomorrow()) else {
                    return slots;
                };
                while date <= end {
                    slots.extend(
                        self.slots_on(date)
                            .into_iter()
                            .filter(|slot| inside(slot.resolution.position())),
                    );
                    let Ok(next) = date.tomorrow() else {
                        break;
                    };
                    date = next;
                }
            }
        }
        slots.sort_by_key(|slot| slot.resolution.position());
        slots
    }

    fn slots_on(&self, date: Date) -> Vec<Slot> {
        let Kind::Calendar { days, times, zone } = &self.kind else {
            return Vec::new();
        };
        if days
            .as_ref()
            .is_some_and(|days| !days.contains(&date.weekday()))
        {
            return Vec::new();
        }
        times
            .iter()
            .filter_map(|time| {
                let local = DateTime::from_parts(date, *time);
                Some(Slot {
                    local,
                    resolution: resolve(zone, local)?,
                })
            })
            .collect()
    }

    /// The schedule's zone, for a calendar or one-time timing.
    pub fn zone(&self) -> Option<&TimeZone> {
        match &self.kind {
            Kind::Once { zone, .. } | Kind::Calendar { zone, .. } => Some(zone),
            Kind::Interval { .. } => None,
        }
    }
}

fn unique<T: PartialEq>(items: &[T]) -> bool {
    items
        .iter()
        .enumerate()
        .all(|(index, item)| !items[..index].contains(item))
}

fn check_times(times: &[String]) -> Result<(), TimingError> {
    if times.is_empty() || times.len() > MAX_TIMES || !unique(times) {
        return Err(timing_error(
            "/timing/times",
            "Times are one to 24 times of day, each listed once.",
        ));
    }
    Ok(())
}

/// How a local time resolves in the zone, or none when it lies outside what the tz database
/// can place.
pub fn resolve(zone: &TimeZone, local: DateTime) -> Option<Resolution> {
    let at = |offset: Offset| {
        offset
            .to_timestamp(local)
            .ok()
            .map(|at| at.as_millisecond())
    };
    Some(match zone.to_ambiguous_timestamp(local).offset() {
        AmbiguousOffset::Unambiguous { offset } => Resolution::Due(at(offset)?),
        AmbiguousOffset::Gap { before, .. } => Resolution::Nonexistent {
            nominal: at(before)?,
        },
        AmbiguousOffset::Fold { before, after } => {
            let (a, b) = (at(before)?, at(after)?);
            Resolution::Fold {
                chosen: a.min(b),
                not_chosen: a.max(b),
            }
        }
    })
}

/// The local time of an instant in a zone, with its offset: `2026-03-27T02:30:00+01:00`.
pub fn local_text(at: i64, zone: &TimeZone) -> Option<String> {
    let timestamp = Timestamp::from_millisecond(at).ok()?;
    let offset = zone.to_offset(timestamp).seconds();
    let sign = if offset < 0 { '-' } else { '+' };
    let magnitude = offset.unsigned_abs();
    Some(format!(
        "{}{sign}{:02}:{:02}",
        zone.to_datetime(timestamp).strftime("%Y-%m-%dT%H:%M:%S"),
        magnitude / 3600,
        magnitude % 3600 / 60
    ))
}

fn local_date(zone: &TimeZone, at: i64) -> Option<Date> {
    Some(
        zone.to_datetime(Timestamp::from_millisecond(at).ok()?)
            .date(),
    )
}

fn interval_next(anchor: i64, every: i64, after: i64) -> i64 {
    if after < anchor {
        anchor
    } else {
        anchor + ((after - anchor) / every + 1) * every
    }
}

/// Reads a proposal as a client sent it: the schema of `spec/scheduling/schedule.schema.json`,
/// then the two rules it can't hold, the time zone's existence and a one-time timing outside a
/// gap (`spec/scheduling/schedules.md`). The refusal names the member at fault; the proposal
/// comes back with the missed-run policy in force after its default applies, and with the
/// overlap choice it states, none reading as `block`.
pub fn check_proposal(value: &Value) -> Result<Proposal, TimingError> {
    let object = value
        .as_object()
        .ok_or_else(|| timing_error("", "A proposal is an object."))?;
    only(
        object,
        "",
        &["overcoil_schedule", "timing", "inputs", "missed", "overlap"],
    )?;
    if object.get("overcoil_schedule") != Some(&Value::from(SCHEDULE_VERSION)) {
        return Err(timing_error(
            "/overcoil_schedule",
            format!("This runtime reads schedule format {SCHEDULE_VERSION}."),
        ));
    }
    let timing = check_timing(object.get("timing"))?;
    let inputs = check_inputs(object.get("inputs"))?;
    let missed = match object.get("missed") {
        None => Missed::Skip,
        Some(missed) => check_missed(missed)?,
    };
    let overlap = object.get("overlap").map(check_overlap).transpose()?;
    Ok(Proposal {
        overcoil_schedule: SCHEDULE_VERSION,
        timing,
        inputs,
        missed: Some(missed),
        overlap,
    })
}

/// Checks the members of an edit decision as it arrived, before it is read into its type: each
/// of `timing`, `inputs`, `missed` and `overlap` it carries must be one a proposal could carry
/// (`spec/scheduling/schedules.md`, editing), and the refusal names the member at fault within
/// the decision, which a value the type can't hold would otherwise not.
pub fn check_edit(decision: &Map<String, Value>) -> Result<(), TimingError> {
    if let Some(timing) = decision.get("timing") {
        check_timing(Some(timing))?;
    }
    if let Some(inputs) = decision.get("inputs") {
        check_inputs(Some(inputs))?;
    }
    if let Some(missed) = decision.get("missed") {
        check_missed(missed)?;
    }
    if let Some(overlap) = decision.get("overlap") {
        check_overlap(overlap)?;
    }
    Ok(())
}

/// Checks a timing, an input set and a missed-run policy as a proposal would carry them: what an
/// edit must satisfy (`spec/scheduling/schedules.md`, editing).
pub fn check_parts(
    timing: &Timing,
    inputs: &SavedInputs,
    missed: &Missed,
) -> Result<(), TimingError> {
    let as_value = |value: Result<Value, serde_json::Error>, field: &str| {
        value.map_err(|_| timing_error(field, "The member can\u{2019}t be read."))
    };
    check_timing(Some(&as_value(serde_json::to_value(timing), "/timing")?))?;
    check_inputs(Some(&as_value(serde_json::to_value(inputs), "/inputs")?))?;
    check_missed(&as_value(serde_json::to_value(missed), "/missed")?)?;
    Ok(())
}

fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

fn only(object: &Map<String, Value>, at: &str, allowed: &[&str]) -> Result<(), TimingError> {
    match object.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => Err(timing_error(
            &format!("{at}/{}", escape(key)),
            format!("{key} is not a member here."),
        )),
        None => Ok(()),
    }
}

fn required<'a>(
    object: &'a Map<String, Value>,
    at: &str,
    name: &str,
) -> Result<&'a Value, TimingError> {
    object
        .get(name)
        .ok_or_else(|| timing_error(&format!("{at}/{name}"), format!("{name} is required.")))
}

fn text<'a>(object: &'a Map<String, Value>, at: &str, name: &str) -> Result<&'a str, TimingError> {
    required(object, at, name)?
        .as_str()
        .ok_or_else(|| timing_error(&format!("{at}/{name}"), format!("{name} is a string.")))
}

fn duration(object: &Map<String, Value>, at: &str, name: &str) -> Result<u64, TimingError> {
    let field = format!("{at}/{name}");
    required(object, at, name)?
        .as_u64()
        .filter(|seconds| DURATION_SECONDS.contains(seconds))
        .ok_or_else(|| {
            timing_error(
                &field,
                "A duration is longer than 60 seconds and at most 366 days.",
            )
        })
}

fn zone_name(object: &Map<String, Value>) -> Result<String, TimingError> {
    let name = text(object, "/timing", "time_zone")?;
    let valid = (1..=64).contains(&name.len())
        && name.split('/').enumerate().all(|(index, part)| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) if index == 0 => {
                    first.is_ascii_alphabetic()
                        && chars.all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c))
                }
                Some(first) => std::iter::once(first)
                    .chain(chars)
                    .all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c)),
                None => false,
            }
        });
    if !valid {
        return Err(timing_error(
            "/timing/time_zone",
            "A time zone is an IANA identifier.",
        ));
    }
    zone(name)?;
    Ok(name.to_owned())
}

fn times(object: &Map<String, Value>) -> Result<Vec<String>, TimingError> {
    let list = required(object, "/timing", "times")?
        .as_array()
        .ok_or_else(|| timing_error("/timing/times", "Times are a list."))?;
    let mut out = Vec::with_capacity(list.len());
    for (index, item) in list.iter().enumerate() {
        match item.as_str() {
            Some(text) if is_clock_time(text) => out.push(text.to_owned()),
            _ => {
                return Err(timing_error(
                    &format!("/timing/times/{index}"),
                    "A time of day is HH:MM.",
                ));
            }
        }
    }
    check_times(&out)?;
    Ok(out)
}

pub(crate) fn check_timing(value: Option<&Value>) -> Result<Timing, TimingError> {
    let object = value
        .ok_or_else(|| timing_error("/timing", "timing is required."))?
        .as_object()
        .ok_or_else(|| timing_error("/timing", "A timing is an object."))?;
    let timing = match text(object, "/timing", "kind")? {
        "once" => {
            only(object, "/timing", &["kind", "local", "time_zone"])?;
            let local = text(object, "/timing", "local")?.to_owned();
            if !is_local_date_time(&local) {
                return Err(timing_error(
                    "/timing/local",
                    "A local date and time is YYYY-MM-DDTHH:MM:SS.",
                ));
            }
            Timing::Once {
                local,
                time_zone: zone_name(object)?,
            }
        }
        "interval" => {
            only(object, "/timing", &["kind", "anchor", "every_seconds"])?;
            let anchor = text(object, "/timing", "anchor")?.to_owned();
            if !is_instant(&anchor) {
                return Err(timing_error(
                    "/timing/anchor",
                    "The anchor is a UTC instant on a whole second.",
                ));
            }
            Timing::Interval {
                anchor,
                every_seconds: duration(object, "/timing", "every_seconds")?,
            }
        }
        "daily" => {
            only(object, "/timing", &["kind", "times", "time_zone"])?;
            Timing::Daily {
                times: times(object)?,
                time_zone: zone_name(object)?,
            }
        }
        "weekly" => {
            only(object, "/timing", &["kind", "days", "times", "time_zone"])?;
            let list = required(object, "/timing", "days")?
                .as_array()
                .ok_or_else(|| timing_error("/timing/days", "Days are a list."))?;
            let mut days = Vec::with_capacity(list.len());
            for (index, item) in list.iter().enumerate() {
                let day = item
                    .as_str()
                    .and_then(|name| Weekday::ALL.iter().copied().find(|d| d.as_str() == name))
                    .ok_or_else(|| {
                        timing_error(&format!("/timing/days/{index}"), "A day is a weekday.")
                    })?;
                days.push(day);
            }
            Timing::Weekly {
                days,
                times: times(object)?,
                time_zone: zone_name(object)?,
            }
        }
        _ => {
            return Err(timing_error(
                "/timing/kind",
                "A timing is once, interval, daily or weekly.",
            ));
        }
    };
    let recurrence = Recurrence::new(&timing)?;
    // A one-time timing whose local time falls in a gap could never have an occurrence.
    if let Kind::Once { local, zone } = &recurrence.kind
        && !matches!(
            resolve(zone, *local),
            Some(Resolution::Due(_) | Resolution::Fold { .. })
        )
    {
        return Err(timing_error(
            "/timing/local",
            "That local time does not exist in the zone: its clocks jump over it.",
        ));
    }
    Ok(timing)
}

/// Whether a name is a parameter name (`spec/policy/invocation.schema.json`, `param_name`).
fn is_param_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=48).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
}

/// The largest integer JSON carries exactly (`int53`).
const INT53: i64 = 9_007_199_254_740_991;

/// Whether an array or object is one a `json` parameter's saved input can hold
/// (`spec/protocol/operations.schema.json`, `value` and `nested_value`): every number a whole
/// number JSON carries exactly, and null allowed within it. Whether a null sits where the
/// parameter's schema allows one is binding's to decide.
fn is_saved_json(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => true,
        Value::Number(number) => number
            .as_i64()
            .is_some_and(|n| (-INT53..=INT53).contains(&n)),
        Value::Array(items) => items.iter().all(is_saved_json),
        Value::Object(members) => members.values().all(is_saved_json),
    }
}

fn check_inputs(value: Option<&Value>) -> Result<SavedInputs, TimingError> {
    let object = value
        .ok_or_else(|| timing_error("/inputs", "inputs is required."))?
        .as_object()
        .ok_or_else(|| timing_error("/inputs", "Inputs are an object."))?;
    let mut inputs = SavedInputs::new();
    for (name, value) in object {
        let field = format!("/inputs/{}", escape(name));
        if !is_param_name(name) {
            return Err(timing_error(
                &field,
                format!("{name} is not a parameter name."),
            ));
        }
        let saved = match value {
            Value::String(text) => SavedValue::Text(text.clone()),
            Value::Bool(flag) => SavedValue::Boolean(*flag),
            Value::Number(number) => match number.as_i64() {
                Some(n) if (-INT53..=INT53).contains(&n) => SavedValue::Integer(n),
                _ => {
                    return Err(timing_error(
                        &field,
                        "A saved integer is a whole number JSON carries exactly.",
                    ));
                }
            },
            Value::Array(_) | Value::Object(_) if is_saved_json(value) => {
                SavedValue::Json(value.clone())
            }
            _ => {
                return Err(timing_error(
                    &field,
                    "A saved input is a string, an integer or a boolean, or a json parameter\u{2019}s \
                     value with whole numbers only, never null itself.",
                ));
            }
        };
        inputs.insert(name.clone(), saved);
    }
    Ok(inputs)
}

fn check_missed(value: &Value) -> Result<Missed, TimingError> {
    let object = value
        .as_object()
        .ok_or_else(|| timing_error("/missed", "A missed-run policy is an object."))?;
    match text(object, "/missed", "policy")? {
        "skip" => {
            only(object, "/missed", &["policy"])?;
            Ok(Missed::Skip)
        }
        "run_latest" => {
            only(object, "/missed", &["policy", "max_lateness_seconds"])?;
            Ok(Missed::RunLatest {
                max_lateness_seconds: duration(object, "/missed", "max_lateness_seconds")?,
            })
        }
        _ => Err(timing_error(
            "/missed/policy",
            "A missed-run policy is skip or run_latest.",
        )),
    }
}

fn check_overlap(value: &Value) -> Result<Overlap, TimingError> {
    Overlap::ALL
        .iter()
        .copied()
        .find(|overlap| value.as_str() == Some(overlap.as_str()))
        .ok_or_else(|| timing_error("/overlap", "An overlap choice is block or skip_quietly."))
}

/// How late an occurrence may be under a missed-run policy and still run: the grace period under
/// `skip`, the maximum lateness under `run_latest` (`spec/scheduling/missed-runs.md`).
pub fn allowed_lateness(missed: &Missed) -> i64 {
    match missed {
        Missed::Skip => GRACE_MS,
        Missed::RunLatest {
            max_lateness_seconds,
        } => i64::try_from(*max_lateness_seconds)
            .unwrap_or(i64::MAX / 1000)
            .saturating_mul(1000)
            .max(GRACE_MS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        parse_instant(text).unwrap()
    }

    #[test]
    fn instants_and_times_have_the_schema_forms() {
        assert!(is_instant("2026-06-01T00:00:00Z"));
        assert!(!is_instant("2026-06-01T00:00:00.000Z"));
        assert!(!is_instant("2026-06-01T24:00:00Z"));
        assert!(is_clock_time("23:59"));
        assert!(!is_clock_time("24:00"));
        assert!(!is_clock_time("9:00"));
        assert!(is_local_date_time("2026-03-29T02:30:00"));
        assert!(!is_local_date_time("2026-03-29T02:30:60"));
        assert!(!is_local_date_time("2026-03-29T02:\u{e9}:0"));
        assert!(!is_instant("2026-03-29T02:\u{e9}:00Z"));
    }

    #[test]
    fn an_interval_summary_counts_without_listing() {
        let recurrence = Recurrence::new(&Timing::Interval {
            anchor: "2026-06-01T00:00:00Z".to_owned(),
            every_seconds: 120,
        })
        .unwrap();
        let summary = recurrence
            .summary(at("2026-06-01T08:02:00Z"), at("2026-06-04T08:02:30Z"))
            .unwrap();
        assert_eq!(summary.first, at("2026-06-01T08:04:00Z"));
        assert_eq!(summary.last, at("2026-06-04T08:02:00Z"));
        assert_eq!(summary.previous, Some(at("2026-06-04T08:00:00Z")));
        assert_eq!(summary.count, 2160);
        assert_eq!(
            recurrence.next_after(at("2026-06-01T00:00:00Z")),
            Some(at("2026-06-01T00:02:00Z"))
        );
        assert_eq!(
            recurrence.next_after(at("2026-05-01T00:00:00Z")),
            Some(at("2026-06-01T00:00:00Z"))
        );
    }

    #[test]
    fn a_calendar_summary_agrees_with_its_slots() {
        let recurrence = Recurrence::new(&Timing::Daily {
            times: vec!["02:30".to_owned(), "09:00".to_owned()],
            time_zone: "Europe/Belgrade".to_owned(),
        })
        .unwrap();
        let (after, until) = (at("2026-03-20T00:00:00Z"), at("2026-04-02T00:00:00Z"));
        let dues: Vec<i64> = recurrence
            .slots(after, until)
            .iter()
            .filter_map(|slot| slot.resolution.due())
            .collect();
        let summary = recurrence.summary(after, until).unwrap();
        assert_eq!(summary.count, dues.len() as u64);
        assert_eq!(summary.first, dues[0]);
        assert_eq!(summary.last, *dues.last().unwrap());
        assert_eq!(summary.previous, Some(dues[dues.len() - 2]));
        assert_eq!(recurrence.summary(until, until), None);
    }

    #[test]
    fn a_one_time_timing_is_due_once() {
        let recurrence = Recurrence::new(&Timing::Once {
            local: "2026-10-25T02:30:00".to_owned(),
            time_zone: "Europe/Belgrade".to_owned(),
        })
        .unwrap();
        let due = at("2026-10-25T00:30:00Z");
        assert_eq!(recurrence.next_after(due - 1), Some(due));
        assert_eq!(recurrence.next_after(due), None);
        assert_eq!(recurrence.summary(0, due).map(|s| s.count), Some(1));
        assert_eq!(recurrence.summary(due, due + 10_000_000), None);
    }

    #[test]
    fn allowed_lateness_follows_the_policy() {
        assert_eq!(allowed_lateness(&Missed::Skip), GRACE_MS);
        assert_eq!(
            allowed_lateness(&Missed::RunLatest {
                max_lateness_seconds: 3600
            }),
            3_600_000
        );
    }
}
