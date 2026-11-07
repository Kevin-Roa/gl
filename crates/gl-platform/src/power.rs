#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerState {
    pub has_battery: bool,
    pub on_battery: bool,
    /// 0..=100 when known.
    pub percent: Option<u8>,
}

impl PowerState {
    /// True when running on battery at or below `threshold` percent (unknown percent counts as no).
    pub fn battery_saver_recommended(&self, threshold: u8) -> bool {
        self.on_battery && self.percent.is_some_and(|p| p <= threshold)
    }
}

pub trait PowerSource: Send + Sync {
    fn state(&self) -> PowerState;
}

/// Reads the real OS state; reports "plugged in, no battery" where unsupported.
pub struct SystemPower;

impl PowerSource for SystemPower {
    fn state(&self) -> PowerState {
        system_state()
    }
}

#[cfg(windows)]
fn system_state() -> PowerState {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
        return PowerState::default();
    }
    from_windows(s.ACLineStatus, s.BatteryFlag, s.BatteryLifePercent)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn from_windows(ac_line: u8, battery_flag: u8, percent: u8) -> PowerState {
    // BatteryFlag: 128 = no system battery, 255 = unknown.
    let has_battery = battery_flag != 128 && battery_flag != 255;
    PowerState {
        has_battery,
        on_battery: has_battery && ac_line == 0,
        percent: (percent <= 100).then_some(percent),
    }
}

/// Interprets one `/sys/class/power_supply/*` entry: `Some` only for batteries.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn from_sysfs(kind: &str, status: &str, capacity: &str) -> Option<PowerState> {
    if kind.trim() != "Battery" {
        return None;
    }
    Some(PowerState {
        has_battery: true,
        on_battery: status.trim() == "Discharging",
        percent: capacity.trim().parse::<u8>().ok().map(|c| c.min(100)),
    })
}

#[cfg(target_os = "linux")]
fn system_state() -> PowerState {
    let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") else {
        return PowerState::default();
    };
    for e in rd.flatten() {
        let p = e.path();
        let read = |f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default();
        if let Some(st) = from_sysfs(&read("type"), &read("status"), &read("capacity")) {
            return st;
        }
    }
    PowerState::default()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn system_state() -> PowerState {
    PowerState::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(PowerState);
    impl PowerSource for Fake {
        fn state(&self) -> PowerState {
            self.0
        }
    }

    #[test]
    fn recommendation() {
        let low = PowerState {
            has_battery: true,
            on_battery: true,
            percent: Some(15),
        };
        assert!(Fake(low).state().battery_saver_recommended(20));
        assert!(!low.battery_saver_recommended(10));
        let plugged = PowerState {
            on_battery: false,
            ..low
        };
        assert!(!plugged.battery_saver_recommended(50));
        let unknown = PowerState {
            percent: None,
            ..low
        };
        assert!(!unknown.battery_saver_recommended(50));
    }

    #[test]
    fn windows_mapping() {
        assert_eq!(
            from_windows(1, 128, 255),
            PowerState {
                has_battery: false,
                on_battery: false,
                percent: None
            }
        );
        let s = from_windows(0, 1, 42);
        assert!(s.on_battery && s.percent == Some(42));
    }

    #[test]
    fn sysfs_parsing() {
        assert_eq!(
            from_sysfs(
                "Mains
", "", ""
            ),
            None
        );
        let s = from_sysfs(
            "Battery
",
            "Discharging
",
            "37
",
        )
        .unwrap();
        assert!(s.has_battery && s.on_battery && s.percent == Some(37));
        let c = from_sysfs("Battery", "Charging", "100").unwrap();
        assert!(!c.on_battery);
        assert_eq!(
            from_sysfs("Battery", "Full", "250").unwrap().percent,
            Some(100)
        );
        assert_eq!(from_sysfs("Battery", "Unknown", "").unwrap().percent, None);
    }

    #[test]
    fn system_does_not_panic() {
        let _ = SystemPower.state();
    }
}
