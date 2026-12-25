//! The words of a slowed GPU's banner (D-146, D-147): what holds it back,
//! the clock it runs at, whether that is normal and what the owner can do,
//! in one row of a 136-column terminal (D-162).
//!
//! `GPU 0 slowed down: power limit 360 W · 2715 of 3090 MHz · normal under
//! load, a limit up to 390 W lifts it`

use dgxtop_core::gpu_state::{ThrottleSeverity, throttle_reasons, throttle_severity};
use dgxtop_core::view::{Banner, BannerLevel, BannerTopic};

use crate::slowdown::GpuSlowdown;

/// Prefix of the topic of a GPU slowdown banner.
const TOPIC_PREFIX: &str = "gpu-slowdown:";

/// NVML's clocks-event bits (`gpu_state::THROTTLE_REASONS`).
const POWER_CAP: u64 = 0x4;
const HARDWARE_SLOWDOWN: u64 = 0x8;
const THERMAL_SLOWDOWN: u64 = 0x20;
const HARDWARE_THERMAL_SLOWDOWN: u64 = 0x40;
const POWER_BRAKE: u64 = 0x80;
const BOARD_LIMIT: u64 = 0x200;
const VOLTAGE_LIMIT: u64 = 0x400;

/// The banner of one slowed GPU, named `label`: an error for heat or a
/// hardware signal, a warning for a power cap.
pub(crate) fn slowdown_banner(label: &str, slowdown: &GpuSlowdown) -> Banner {
    let level = match throttle_severity(slowdown.reasons) {
        Some(ThrottleSeverity::Alert) => BannerLevel::Error,
        _ => BannerLevel::Warning,
    };
    let mut parts = vec![causes_text(slowdown)];
    if let Some((now, maximum)) = slowdown.clock_mhz {
        parts.push(format!("{now:.0} of {maximum:.0} MHz"));
    }
    parts.extend(advice(slowdown));
    Banner {
        level,
        text: format!("{label} slowed down: {}", parts.join(" · ")),
        topic: Some(BannerTopic {
            subject: format!("{TOPIC_PREFIX}{}", slowdown.gpu.as_str()),
            causes: slowdown.reasons,
        }),
    }
}

/// Every reason in words, joined: `power limit 360 W, too hot (88 °C)`.
fn causes_text(slowdown: &GpuSlowdown) -> String {
    let causes: Vec<String> = throttle_reasons(slowdown.reasons)
        .map(|reason| cause_text(reason.bit, reason.label, slowdown))
        .collect();
    causes.join(", ")
}

fn cause_text(bit: u64, label: &str, slowdown: &GpuSlowdown) -> String {
    match bit {
        POWER_CAP => slowdown.power_limit_w.map_or_else(
            || "power limit".to_owned(),
            |limit| format!("power limit {limit:.0} W"),
        ),
        THERMAL_SLOWDOWN => format!("too hot{}", degrees(slowdown)),
        HARDWARE_THERMAL_SLOWDOWN => "hardware heat protection".to_owned(),
        HARDWARE_SLOWDOWN => "hardware signal (heat or power supply)".to_owned(),
        POWER_BRAKE => "power brake (the system asks it to draw less)".to_owned(),
        VOLTAGE_LIMIT => "voltage limit".to_owned(),
        BOARD_LIMIT => "board limit".to_owned(),
        _ => label.to_owned(),
    }
}

/// ` (88 °C)`, or nothing without a reading.
fn degrees(slowdown: &GpuSlowdown) -> String {
    slowdown
        .temperature_c
        .map_or_else(String::new, |celsius| format!(" ({celsius:.0} °C)"))
}

/// What the owner can make of the reasons, each said once: a power cap
/// or the voltage limit is normal under load, and a power cap can be
/// raised while the board allows more; heat and hardware signals point at
/// the cooling or the power supply.
fn advice(slowdown: &GpuSlowdown) -> Vec<String> {
    let reasons = slowdown.reasons;
    let mut advice = Vec::new();
    if reasons & (POWER_CAP | VOLTAGE_LIMIT | BOARD_LIMIT) != 0 {
        advice.push(format!("normal under load{}", raise_hint(slowdown)));
    }
    if reasons & (THERMAL_SLOWDOWN | HARDWARE_THERMAL_SLOWDOWN) != 0 {
        advice.push("check the fans and airflow".to_owned());
    }
    if reasons & (HARDWARE_SLOWDOWN | POWER_BRAKE) != 0 {
        advice.push("check the cooling, power supply and power cables".to_owned());
    }
    advice
}

/// How far a power cap can be raised; nothing for other reasons, which
/// no setting lifts.
fn raise_hint(slowdown: &GpuSlowdown) -> String {
    if slowdown.reasons & POWER_CAP == 0 {
        return String::new();
    }
    match (slowdown.power_limit_w, slowdown.power_limit_maximum_w) {
        (Some(limit), Some(maximum)) if maximum > limit + 0.5 => {
            format!(", a limit up to {maximum:.0} W lifts it")
        }
        (_, Some(_)) => ", the board allows no higher limit".to_owned(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::identity::EntityId;

    fn slowed(reasons: u64) -> GpuSlowdown {
        GpuSlowdown {
            gpu: EntityId::new("gpu:GPU-aaaa1111").unwrap(),
            reasons,
            clock_mhz: Some((2715.0, 3090.0)),
            power_limit_w: Some(360.0),
            power_limit_maximum_w: Some(390.0),
            temperature_c: Some(88.0),
        }
    }

    /// A power cap names the limit, says it is expected and how far the
    /// limit can be raised; it is a warning the user may hide.
    #[test]
    fn a_power_cap_names_its_limit_and_how_to_raise_it() {
        let banner = slowdown_banner("GPU 0", &slowed(POWER_CAP));
        assert_eq!(banner.level, BannerLevel::Warning);
        assert_eq!(
            banner.text,
            "GPU 0 slowed down: power limit 360 W · 2715 of 3090 MHz \
             · normal under load, a limit up to 390 W lifts it"
        );
        assert_eq!(
            banner.topic,
            Some(BannerTopic {
                subject: "gpu-slowdown:gpu:GPU-aaaa1111".into(),
                causes: POWER_CAP,
            })
        );
    }

    /// The voltage limit, which an RTX 5080 under load reports, is normal;
    /// no power limit is offered.
    #[test]
    fn the_voltage_limit_is_normal_under_load() {
        let banner = slowdown_banner("GPU 0", &slowed(VOLTAGE_LIMIT));
        assert_eq!(banner.level, BannerLevel::Warning);
        assert_eq!(
            banner.text,
            "GPU 0 slowed down: voltage limit · 2715 of 3090 MHz · normal under load"
        );
        assert!(
            slowdown_banner("GPU 0", &slowed(BOARD_LIMIT))
                .text
                .contains(": board limit · ")
        );
    }

    /// Both limits at once still leave room for the key at the right of a
    /// 136-column row.
    #[test]
    fn a_banner_of_two_limits_takes_one_row() {
        let banner = slowdown_banner("GPU 1", &slowed(POWER_CAP | VOLTAGE_LIMIT));
        assert!(banner.text.chars().count() <= 121, "{}", banner.text);
    }

    /// At the board's highest limit nothing can be raised; without the
    /// readings the cause is still said in words.
    #[test]
    fn a_power_cap_at_the_highest_limit_or_without_readings() {
        let mut highest = slowed(POWER_CAP);
        highest.power_limit_w = Some(390.0);
        assert!(
            slowdown_banner("GPU 0", &highest)
                .text
                .ends_with("normal under load, the board allows no higher limit")
        );
        let bare = GpuSlowdown {
            clock_mhz: None,
            power_limit_w: None,
            power_limit_maximum_w: None,
            temperature_c: None,
            ..slowed(POWER_CAP)
        };
        assert_eq!(
            slowdown_banner("GPU 0", &bare).text,
            "GPU 0 slowed down: power limit · normal under load"
        );
    }

    /// Heat is an error with its temperature and the advice to check the
    /// cooling, each piece of advice said once.
    #[test]
    fn heat_and_hardware_signals_say_what_to_check() {
        let banner = slowdown_banner(
            "GPU 1",
            &slowed(THERMAL_SLOWDOWN | HARDWARE_THERMAL_SLOWDOWN | POWER_BRAKE),
        );
        assert_eq!(banner.level, BannerLevel::Error);
        assert_eq!(
            banner.text,
            "GPU 1 slowed down: too hot (88 °C), hardware heat protection, \
             power brake (the system asks it to draw less) \
             · 2715 of 3090 MHz · check the fans and airflow \
             · check the cooling, power supply and power cables"
        );
        assert!(
            slowdown_banner("GPU 1", &slowed(HARDWARE_SLOWDOWN))
                .text
                .contains("hardware signal (heat or power supply)")
        );
    }
}
