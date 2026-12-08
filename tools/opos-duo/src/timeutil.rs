// SPDX-License-Identifier: GPL-3.0-or-later

/// UTC civil date calculated without platform date libraries.
pub fn utc_iso(secs_since_epoch: u64) -> String {
    let z = i128::from(secs_since_epoch / 86400) + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i128::from(month <= 2);
    let t = secs_since_epoch % 86400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        t / 3600,
        t / 60 % 60,
        t % 60
    )
}

pub fn now_utc_iso() -> String {
    utc_iso(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() {
        for (seconds, expected) in [
            (0, "1970-01-01T00:00:00Z"),
            (951782400, "2000-02-29T00:00:00Z"),
            (1767225599, "2025-12-31T23:59:59Z"),
            (1767225600, "2026-01-01T00:00:00Z"),
            (1796515200, "2026-12-06T00:00:00Z"),
        ] {
            assert_eq!(utc_iso(seconds), expected, "epoch {seconds}");
        }
    }
}
