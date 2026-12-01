//! Li-ion battery level from the measured voltage.

/// Approximate charge in percent for a cell voltage in millivolts.
pub fn percent(mv: u32) -> u8 {
    // (mV, %) - Seeed's calibration for the reTerminal E-series (ESPHome
    // cookbook), measured the same way (ADC1 GPIO1 x2), except the top point:
    // Seeed uses 4.15 V = 100 %, but a fully charged battery reads 4.08-4.09 V
    // on this board, so 4.08 V = 100 %.
    const CURVE: [(u32, u32); 12] = [
        (3270, 0),
        (3300, 5),
        (3410, 10),
        (3490, 20),
        (3580, 30),
        (3680, 40),
        (3750, 50),
        (3800, 60),
        (3850, 70),
        (3910, 80),
        (3960, 90),
        (4080, 100),
    ];
    if mv <= CURVE[0].0 {
        return 0;
    }
    for w in CURVE.windows(2) {
        let ((v0, p0), (v1, p1)) = (w[0], w[1]);
        if mv <= v1 {
            return (p0 + (mv - v0) * (p1 - p0) / (v1 - v0)) as u8;
        }
    }
    100
}

/// SY6974B charger (I2C 0x6B, on E1002 boards from V1.2; older ones have a
/// charger without I2C): its status register REG08 says if it charges.
pub const CHARGER_ADDR: u8 = 0x6B;
pub const CHARGER_STATUS_REG: u8 = 0x08;

/// REG08 bits 4:3 (CHRG_STAT): 1 pre-charge, 2 fast charge = charging;
/// 0 not charging (no power), 3 done (full).
pub fn charging(status: u8) -> bool {
    matches!((status >> 3) & 0b11, 1 | 2)
}

/// The level shown: while charging the cell reads higher than it holds, so
/// 100 % only once the charger says it is done.
pub fn shown_percent(mv: u32, charging: bool) -> u8 {
    if charging {
        percent(mv).min(99)
    } else {
        percent(mv)
    }
}

/// Below this charge no sync (Wi-Fi draws far more than a panel refresh):
/// the screen asks for the charger instead.
pub const MIN_SYNC_PERCENT: u8 = 5;

pub fn too_low_to_sync(mv: u32) -> bool {
    percent(mv) < MIN_SYNC_PERCENT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_percent_follows_seeeds_calibration() {
        // Seeed's reTerminal E-series table (ESPHome cookbook, same ADC x2 measurement)
        assert_eq!(percent(3960), 90);
        assert_eq!(percent(3750), 50);
        assert_eq!(percent(3490), 20);
        assert_eq!(percent(3270), 0);
        // a full battery reads 4.082-4.088 V on this board after hours on the
        // charger: that is 100 %
        assert_eq!(percent(4082), 100);
        assert_eq!(percent(4020), 95);
        assert_eq!(percent(4200), 100);
        assert_eq!(percent(5000), 100);
        assert_eq!(percent(3000), 0);
        let mut last = 0;
        for mv in (3000..=4300).step_by(10) {
            let p = percent(mv);
            assert!(p >= last, "not monotonic at {mv}");
            last = p;
        }
    }

    #[test]
    #[allow(clippy::unusual_byte_groupings)] // grouped as REG08's fields
    fn charger_status_says_if_it_charges() {
        assert!(!charging(0b000_00_100), "power good, not charging");
        assert!(charging(0b001_01_100), "pre-charge");
        assert!(charging(0b001_10_100), "fast charge");
        assert!(!charging(0b001_11_100), "done");
        assert!(!charging(0), "no power");
    }

    #[test]
    fn full_only_when_the_charger_is_done() {
        assert_eq!(shown_percent(4150, true), 99);
        assert_eq!(shown_percent(4150, false), 100);
        assert_eq!(shown_percent(3750, true), 50);
    }

    #[test]
    fn too_low_to_sync_below_5_percent() {
        assert!(too_low_to_sync(3299), "{} %", percent(3299));
        assert!(!too_low_to_sync(3300), "5 %");
        assert!(too_low_to_sync(3000));
        assert!(!too_low_to_sync(3700));
    }
}
