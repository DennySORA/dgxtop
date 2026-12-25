//! The clocks of the host, and how far its local time is from UTC.

use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dgxtop_core::clock::TimeProvider;
use nix::time::{ClockId, clock_gettime};

/// The kernel's clocks.
///
/// `CLOCK_BOOTTIME` goes on while the machine sleeps, so what is old stays
/// old after it wakes up.
#[derive(Debug, Clone, Copy, Default)]
pub struct BootClock;

impl TimeProvider for BootClock {
    fn now_boot_ns(&self) -> u64 {
        // Every kernel this program runs on has the clock.
        clock_gettime(ClockId::CLOCK_BOOTTIME).map_or(0, |now| {
            u64::try_from(Duration::from(now).as_nanos()).unwrap_or(u64::MAX)
        })
    }

    fn now_utc_ns(&self) -> i128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i128::try_from(since.as_nanos()).unwrap_or(i128::MAX)
            })
    }
}

/// Seconds the local time is east of UTC now, 0 when nothing tells it.
///
/// `date` asks the C library, which knows `TZ`, `/etc/localtime` and summer
/// time; safe Rust has no way to ask it. That takes a millisecond, once at
/// the start: a time zone that changes later is not followed.
#[must_use]
pub fn local_utc_offset_s() -> i32 {
    told_by(&mut Command::new("/bin/date")).unwrap_or(0)
}

fn told_by(date: &mut Command) -> Option<i32> {
    let date = date.arg("+%z").stdin(Stdio::null()).stderr(Stdio::null());
    seconds_east(
        std::str::from_utf8(&date.output().ok()?.stdout)
            .ok()?
            .trim(),
    )
}

/// Of `+0800` or `-0330`.
fn seconds_east(offset: &str) -> Option<i32> {
    let (sign, digits) = offset.split_at_checked(1)?;
    let digits: i32 = digits.parse().ok()?;
    let seconds = (digits / 100 * 60 + digits % 100) * 60;
    match sign {
        "+" => Some(seconds),
        "-" => Some(-seconds),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_time_is_so_many_seconds_east_of_utc() {
        for (offset, seconds) in [
            ("+0800", Some(28_800)),
            ("-0330", Some(-12_600)),
            ("+0000", Some(0)),
            ("0800", None),
            ("+CST", None),
            ("", None),
        ] {
            assert_eq!(seconds_east(offset), seconds, "{offset}");
        }
        let told_in = |zone| told_by(Command::new("/bin/date").env("TZ", zone));
        assert_eq!(told_in("CST-8"), Some(28_800));
        assert_eq!(told_in("<-0330>3:30"), Some(-12_600));
        assert_eq!(told_by(&mut Command::new("/no/such/date")), None);
    }

    #[test]
    fn the_boot_clock_only_goes_forward_and_counts_since_the_boot() {
        let up: f64 = std::fs::read_to_string("/proc/uptime")
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let started = Duration::from_nanos(BootClock.now_boot_ns());
        assert!((started.as_secs_f64() - up).abs() < 5.0, "{started:?}");
        let mut previous = BootClock.now_boot_ns();
        for _ in 0..10_000 {
            let now = BootClock.now_boot_ns();
            assert!(now >= previous);
            previous = now;
        }
        std::thread::sleep(Duration::from_millis(2));
        assert!(BootClock.now_boot_ns() >= previous + 2_000_000);
        // 2026-01-01.
        assert!(BootClock.now_utc_ns() > 1_767_225_600_000_000_000);
    }
}
