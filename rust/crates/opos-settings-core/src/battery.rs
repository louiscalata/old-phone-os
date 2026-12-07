// SPDX-License-Identifier: GPL-3.0-or-later
// Expected gauge count only; gauges are not mapped to physical halves.
pub const EXPECTED_GAUGE_COUNT: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Charging,
    Full,
    Discharging,
    Unknown,
}
impl Status {
    pub fn parse(s: &str) -> Self {
        match s {
            "Charging" => Self::Charging,
            "Full" => Self::Full,
            "Discharging" => Self::Discharging,
            _ => Self::Unknown,
        }
    }
}
#[derive(Debug, Clone)]
pub struct Gauge {
    pub name: String,
    pub charge_now: Option<u64>,
    pub charge_full: u64,
    pub charge_full_design: Option<u64>,
    pub status: Status,
    pub temperature: Option<i32>,
    pub health: Option<String>,
    pub stale: bool,
}
impl Gauge {
    pub fn level(&self) -> Option<u8> {
        self.charge_now
            .filter(|_| self.charge_full > 0)
            .map(|n| charge_percent(n.into(), self.charge_full.into()))
    }
    pub fn health_ratio(&self) -> Option<f64> {
        self.charge_full_design
            .filter(|d| *d > 0)
            .map(|d| (self.charge_full as f64 / same_unit(self.charge_full, d) as f64).min(1.0))
    }
}

fn charge_percent(now: u128, full: u128) -> u8 {
    let ratio = if full <= 1 << f64::MANTISSA_DIGITS || now == 0 || now >= full {
        now as f64 / full as f64
    } else {
        // Python rounds the quotient of the integers to a float. Casting the operands
        // separately can shift that quotient when their values exceed float precision.
        let mut remainder = now;
        let mut significand = 0_u64;
        let mut exponent = 0;
        while significand < 1 << (f64::MANTISSA_DIGITS - 1) {
            significand <<= 1;
            exponent -= 1;
            // Compare 2 * remainder with full without overflowing u128.
            let complement = full - remainder;
            if remainder >= complement {
                significand |= 1;
                remainder -= complement;
            } else {
                remainder *= 2;
            }
        }
        let complement = full - remainder;
        if remainder > complement || (remainder == complement && significand & 1 == 1) {
            significand += 1;
        }
        significand as f64 * 2.0_f64.powi(exponent)
    };
    (ratio * 100.0).trunc().clamp(0.0, 100.0) as u8
}

pub fn same_unit(full: u64, design: u64) -> u64 {
    if design > 0 && full as u128 > design as u128 * 50 {
        design.saturating_mul(1000)
    } else {
        design
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum BatteryError {
    NoValidChargePairs,
}
#[derive(Debug, PartialEq, Eq)]
pub struct BatterySummary {
    pub level: u8,
    pub status: Status,
    pub degraded: bool,
}
pub fn aggregate(gauges: &[Gauge]) -> Result<BatterySummary, BatteryError> {
    let (now, full) = gauges
        .iter()
        .filter_map(|g| {
            g.charge_now
                .filter(|_| g.charge_full > 0)
                .map(|now| (now as u128, g.charge_full as u128))
        })
        .fold((0, 0), |(now, full), (n, f)| (now + n, full + f));
    if full == 0 {
        return Err(BatteryError::NoValidChargePairs);
    }
    let status = if gauges.iter().any(|g| g.status == Status::Charging) {
        Status::Charging
    } else if gauges.len() == EXPECTED_GAUGE_COUNT
        && gauges.iter().all(|g| g.status == Status::Full)
    {
        Status::Full
    } else if gauges.iter().any(|g| g.status == Status::Discharging) {
        Status::Discharging
    } else {
        Status::Unknown
    };
    Ok(BatterySummary {
        level: charge_percent(now, full),
        status,
        degraded: gauges.len() != EXPECTED_GAUGE_COUNT
            || gauges
                .iter()
                .any(|g| g.stale || g.charge_now.is_none() || g.charge_full == 0),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn gauge(full: u64, design: u64, now: Option<u64>, status: Status) -> Gauge {
        Gauge {
            name: "ExampleGauge".into(),
            charge_full: full,
            charge_full_design: Some(design),
            charge_now: now,
            status,
            temperature: Some(250),
            health: None,
            stale: false,
        }
    }
    #[test]
    fn weighted_and_units() {
        let g = vec![
            gauge(2764000, 2707, Some(1382000), Status::Charging),
            gauge(756000, 755, Some(756000), Status::Full),
        ];
        assert_eq!(same_unit(2764000, 2707), 2707000);
        assert_eq!(same_unit(756000, 755), 755000);
        assert_eq!(
            aggregate(&g).unwrap(),
            BatterySummary {
                level: 60,
                status: Status::Charging,
                degraded: false
            }
        );
        assert_eq!(g[0].level(), Some(50));
        assert_eq!(g[0].health_ratio(), Some(1.0));
        assert_eq!(same_unit(100, 100), 100);
    }
    #[test]
    fn gauge_level_matches_python_float_truncation() {
        assert_eq!(
            gauge(200, 200, Some(58), Status::Discharging).level(),
            Some(28)
        );
        assert_eq!(
            gauge(
                9_007_199_254_740_993,
                100,
                Some(1_080_863_910_568_919),
                Status::Discharging,
            )
            .level(),
            Some(11)
        );
    }
    #[test]
    fn full_requires_every_gauge() {
        let full = gauge(100, 100, Some(100), Status::Full);
        assert_eq!(
            aggregate(&[full.clone(), full.clone()]).unwrap().status,
            Status::Full
        );
        let unknown = gauge(100, 100, Some(50), Status::Unknown);
        assert_eq!(aggregate(&[full, unknown]).unwrap().status, Status::Unknown);
        let mixed = [
            gauge(100, 100, Some(50), Status::Discharging),
            gauge(300, 300, Some(225), Status::Discharging),
        ];
        assert_eq!(aggregate(&mixed).unwrap().level, 68);
        assert_eq!(same_unit(5000, 100), 100);
        assert_eq!(same_unit(5001, 100), 100000);
    }
    #[test]
    fn degraded_and_zero() {
        let mut g = gauge(100, 100, Some(50), Status::Full);
        g.stale = true;
        assert!(aggregate(&[g.clone()]).unwrap().degraded);
        g.stale = false;
        g.charge_now = None;
        assert_eq!(aggregate(&[g]), Err(BatteryError::NoValidChargePairs));
        assert_eq!(
            aggregate(&[gauge(0, 0, Some(0), Status::Full)]),
            Err(BatteryError::NoValidChargePairs)
        );
        assert_eq!(aggregate(&[]), Err(BatteryError::NoValidChargePairs));
    }
}
