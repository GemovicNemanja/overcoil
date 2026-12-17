//! The runtime's clocks, behind interfaces so tests choose the instant, and the scheduler's
//! wait.
//!
//! A due instant is a wall-clock instant, so the scheduler reads the wall clock to decide what is
//! due (decision 0001). It also reads two clocks that never jump, to label why an occurrence was
//! late: one that counts time asleep and one that doesn't. The first minus the second grows by
//! the time spent asleep, and the wall clock minus the first changes when the wall clock is set.
//! Neither boot clock is ordered against the other in one reading: they are read one after the
//! other, each to the millisecond, and on macOS only the first follows the time service's rate
//! adjustments, so uptime can be the larger on a machine that has not slept. Only the change in
//! their difference between two readings means anything.
//!
//! A flow keeps its deadline, its parks and its offers on a clock of its own
//! ([`Clock::flow_clock`], decision 0017): one that counts sleep and that setting the wall clock
//! never moves, read with the boot session it counts from and the wall clock.
//!
//! A detached step counts the runs it started each day in the time zone the clock is set to
//! ([`Clock::time_zone`], [`day_started_at`]).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use overcoil_store::flows::FlowClock;

/// One reading of the clocks the scheduler compares, in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readings {
    /// Unix time: the clock due instants are read on, which jumps when it is set.
    pub wall_ms: i64,
    /// Time since boot, counting time asleep.
    pub continuous_ms: i64,
    /// Time since boot, not counting time asleep.
    pub uptime_ms: i64,
    /// The boot session: the two boot clocks start again from zero in a new one.
    pub boot: String,
}

/// A source of the current instant in Unix milliseconds.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;

    /// The scheduler's reading. A clock that knows only the wall clock gives the boot clocks the
    /// same value, so its readings never show sleep or a clock set.
    fn readings(&self) -> Readings {
        let now = self.now_ms();
        Readings {
            wall_ms: now,
            continuous_ms: now,
            uptime_ms: now,
            boot: String::new(),
        }
    }

    /// The flow's clock (decision 0017, point 5): the boot session, a clock that counts time
    /// asleep and the wall clock, read together. A clock that knows only the wall clock gives
    /// the wall clock as its continuous reading too, so its deadlines move with the wall clock.
    fn flow_clock(&self) -> FlowClock {
        let readings = self.readings();
        FlowClock {
            boot: readings.boot,
            continuous_ms: readings.continuous_ms,
            wall_ms: readings.wall_ms,
        }
    }

    /// The time zone the clock is set to, read when it is asked, so a change of zone counts
    /// from the next reading on. A clock that names none is in UTC.
    fn time_zone(&self) -> TimeZone {
        TimeZone::UTC
    }
}

/// Where the Mac keeps the link to its time zone, which System Settings sets.
const LOCALTIME: &str = "/etc/localtime";

/// The time zone a link to the zoneinfo database names (`overcoil_protocol::time::zone_of_link`),
/// the way the app reads the zone it writes a schedule in; UTC when the link names none or the
/// time zone database lacks the name, so the local day is never unknown.
pub fn zone_of_link(target: Option<&Path>) -> TimeZone {
    target
        .and_then(|target| overcoil_protocol::time::zone_of_link(&target.to_string_lossy()))
        .and_then(|name| TimeZone::get(&name).ok())
        .unwrap_or(TimeZone::UTC)
}

/// The wall-clock instant the local day holding `wall_ms` started, in `zone`: its first instant,
/// midnight or, on a day whose midnight a transition skips, the first instant after it. A
/// reading outside the range the time zone can express counts its day from the reading itself.
pub fn day_started_at(zone: &TimeZone, wall_ms: i64) -> i64 {
    Timestamp::from_millisecond(wall_ms)
        .ok()
        .and_then(|instant| instant.to_zoned(zone.clone()).start_of_day().ok())
        .map_or(wall_ms, |start| start.timestamp().as_millisecond())
}

/// The system clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
            .unwrap_or(0)
    }

    fn readings(&self) -> Readings {
        crate::platform::clock_readings(self.now_ms())
    }

    fn flow_clock(&self) -> FlowClock {
        crate::platform::flow_clock(self.now_ms())
    }

    /// The Mac's zone, read from its link at each call, so a zone changed in System Settings
    /// counts from the next reading.
    fn time_zone(&self) -> TimeZone {
        zone_of_link(std::fs::read_link(LOCALTIME).ok().as_deref())
    }
}

/// What the scheduler waits on between evaluations (decision 0001): a deadline on a clock that
/// keeps counting while the Mac sleeps, and the system's notifications that the wall clock was
/// set, the time zone changed or the power state changed (decision 0041). Any of them, or
/// [`Waiter::nudge`], ends the wait, and the scheduler then evaluates everything again, so a wait
/// that ends early or twice is harmless.
pub trait Waiter: Send + Sync {
    /// Blocks until the wall clock reaches `deadline_ms`, measured from `now_ms` on a clock that
    /// counts sleep, or until a clock, time zone or power state change or a nudge.
    fn wait_until(&self, deadline_ms: i64, now_ms: i64);

    /// Ends the current wait, or the next one when none is under way.
    fn nudge(&self);

    /// The system's power state, read afresh at every call. A timer that came due while the Mac
    /// slept fires as it wakes, to a maintenance wake, a dark wake, when macOS runs for its own
    /// work with no display or sound and sleeps again, or to the person's full wake; only in the
    /// full wake does the scheduler settle anything (`spec/scheduling/missed-runs.md`, events). A
    /// platform that has no such state is always fully awake.
    fn power(&self) -> Power {
        Power::FullyAwake
    }
}

/// The system's power state as the scheduler reads it (decision 0042).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Power {
    /// The person's wake.
    #[default]
    FullyAwake,
    /// A maintenance wake: the processor runs without the display.
    DarkWake,
    /// The system reads as asleep: a sleep is beginning, or the Mac is waking and the system has
    /// not yet recorded which wake it is.
    Asleep,
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: i64 = 60 * 60 * 1000;

    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    /// The runtime's zone is the one the Mac's link names, as the app reads it; a link that
    /// names none, or a name the database lacks, is UTC.
    #[test]
    fn the_zone_is_the_one_the_macs_link_names() {
        let zone = zone_of_link(Some(Path::new("/var/db/timezone/zoneinfo/Europe/Belgrade")));
        assert_eq!(zone.iana_name(), Some("Europe/Belgrade"));
        // 03:00 in Belgrade on a winter day is 02:00 in UTC.
        let three = jiff::civil::date(2026, 12, 17)
            .at(3, 0, 0, 0)
            .to_zoned(zone)
            .unwrap();
        assert_eq!(three.timestamp(), "2026-12-17T02:00:00Z".parse().unwrap());
        for named_none in [
            None,
            Some(Path::new("/etc/localtime")),
            Some(Path::new("/usr/share/zoneinfo/Nowhere/Atlantis")),
        ] {
            assert_eq!(zone_of_link(named_none), TimeZone::UTC, "{named_none:?}");
        }
    }

    #[test]
    fn a_day_starts_at_local_midnight() {
        let belgrade = TimeZone::get("Europe/Belgrade").unwrap();
        // 21:59 UTC is still the 15th in Belgrade, two hours ahead; 22:00 is the 16th.
        assert_eq!(
            day_started_at(&belgrade, at("2026-10-15T21:59:59.999Z")),
            at("2026-10-14T22:00:00Z")
        );
        assert_eq!(
            day_started_at(&belgrade, at("2026-10-15T22:00:00Z")),
            at("2026-10-15T22:00:00Z")
        );
        // The day the clocks go back is 25 hours long, and starts at its own midnight.
        assert_eq!(
            day_started_at(&belgrade, at("2026-10-25T21:00:00Z")),
            at("2026-10-24T22:00:00Z")
        );
        assert_eq!(
            day_started_at(&TimeZone::UTC, at("2026-10-15T07:00:00Z")),
            at("2026-10-15T07:00:00Z") - 7 * HOUR_MS
        );
    }

    #[test]
    fn a_day_whose_midnight_is_skipped_starts_after_the_gap() {
        // Santiago moves its clocks from midnight to 01:00 on 2026-09-06.
        let santiago = TimeZone::get("America/Santiago").unwrap();
        assert_eq!(
            day_started_at(&santiago, at("2026-09-06T12:00:00Z")),
            at("2026-09-06T04:00:00Z")
        );
    }
}
