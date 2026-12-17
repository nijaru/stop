use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber};
use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState as State};

use super::{Battery, Sensors};
use crate::monitor::io_kit::{Entries, dictionary_number};

pub(super) fn read() -> Sensors {
    let mut result = Sensors {
        thermal: match NSProcessInfo::processInfo().thermalState() {
            State::Nominal => Some("nominal"),
            State::Fair => Some("fair"),
            State::Serious => Some("serious"),
            State::Critical => Some("critical"),
            _ => None,
        },
        ..Default::default()
    };
    let Some(pack) = Entries::matching(c"AppleSmartBattery").and_then(|mut entries| entries.next())
    else {
        return result;
    };
    let flag = |key| Some(pack.property(key)?.downcast_ref::<CFBoolean>()?.as_bool());
    let number = |key| pack.property(key)?.downcast_ref::<CFNumber>()?.as_i64();
    let status = match (
        flag("IsCharging"),
        flag("FullyCharged"),
        flag("ExternalConnected"),
    ) {
        (Some(true), _, _) => Some("charging"),
        (_, Some(true), _) => Some("full"),
        (Some(false), _, Some(true)) => Some("plugged"),
        (Some(false), _, Some(false)) => Some("on battery"),
        _ => None,
    };
    if flag("BatteryInstalled") != Some(false) {
        result.battery = Some(Battery {
            percent: number("CurrentCapacity")
                .zip(number("MaxCapacity"))
                .and_then(|(now, max)| percent(now, max)),
            status,
        });
    }
    // Apple silicon exposes the whole machine's load in mW. SystemPowerIn
    // is adapter input and can include charging; neither is CPU power.
    result.system_w = pack
        .property("PowerTelemetryData")
        .and_then(|data| dictionary_number(data.downcast_ref::<CFDictionary>()?, "SystemLoad"))
        .and_then(system_watts);
    result
}

fn system_watts(mw: i64) -> Option<f64> {
    (1..=1_000_000).contains(&mw).then_some(mw as f64 / 1000.0)
}

#[test]
fn system_load_is_milliwatts() {
    assert_eq!(system_watts(46179), Some(46.179));
    assert_eq!(system_watts(0), None);
    assert_eq!(system_watts(-1), None);
}

fn percent(now: i64, max: i64) -> Option<u8> {
    (max > 0 && (0..=max).contains(&now)).then(|| (100.0 * now as f64 / max as f64).round() as u8)
}

#[test]
fn capacity_can_be_percent_or_charge() {
    assert_eq!(percent(80, 100), Some(80));
    assert_eq!(percent(2500, 5000), Some(50));
    assert_eq!(percent(0, 0), None);
    assert_eq!(percent(-1, 100), None);
    assert_eq!(percent(101, 100), None);
}
