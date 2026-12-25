//! Laptop battery and Energy saver state.
use super::Battery;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// Battery flag bits from `SYSTEM_POWER_STATUS`.
const CHARGING: u8 = 8;
const NO_BATTERY: u8 = 128;

pub fn read() -> (Option<Battery>, bool) {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return (None, false);
    }
    // 255 means "unknown", which also has the no-battery bit set.
    let battery = (status.BatteryFlag & NO_BATTERY == 0 && status.BatteryLifePercent <= 100)
        .then(|| Battery {
            percent: status.BatteryLifePercent,
            charging: status.BatteryFlag & CHARGING != 0,
            plugged: status.ACLineStatus == 1,
            // u32::MAX means "unknown".
            minutes: (status.BatteryLifeTime != u32::MAX).then(|| rounded(status.BatteryLifeTime / 60)),
        });
    (battery, status.SystemStatusFlag == 1)
}

/// Whole hours from one hour up, else steps of five minutes.
fn rounded(minutes: u32) -> u32 {
    let step = if minutes >= 60 { 60 } else { 5 };
    minutes / step * step
}

impl Battery {
    /// What someone asks after the percentage.
    pub fn detail(&self) -> String {
        match self.minutes {
            _ if self.charging => "Charging".into(),
            _ if self.plugged && self.percent == 100 => "Full".into(),
            _ if self.plugged => "Plugged in".into(),
            Some(minutes @ 60..) => format!("{} h left", minutes / 60),
            Some(minutes @ 5..) => format!("{minutes} min left"),
            Some(_) => "Almost empty".into(),
            None => "On battery".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_says_how_long_is_left() {
        let battery = |charging, plugged, minutes: Option<u32>| Battery { percent: 50, charging, plugged, minutes: minutes.map(rounded) }.detail();
        assert_eq!(battery(true, true, None), "Charging");
        assert_eq!(battery(false, true, None), "Plugged in");
        assert_eq!(Battery { percent: 100, charging: false, plugged: true, minutes: None }.detail(), "Full");
        assert_eq!(battery(false, false, Some(219)), "3 h left");
        assert_eq!(battery(false, false, Some(44)), "40 min left");
        assert_eq!(battery(false, false, Some(3)), "Almost empty");
        assert_eq!(battery(false, false, None), "On battery");
    }
}
