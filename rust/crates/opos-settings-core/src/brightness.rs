// SPDX-License-Identifier: GPL-3.0-or-later
pub const CURVE: [(i32, i32); 8] = [
    (1, 3),
    (20, 22),
    (40, 48),
    (60, 74),
    (90, 107),
    (128, 147),
    (200, 211),
    (255, 245),
];
pub fn panel_value(level: i32) -> i32 {
    if level <= 1 {
        return 3;
    }
    if level >= 255 {
        return 245;
    }
    for pair in CURVE.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        if level <= x1 {
            let value = y0 as f64 + (level - x0) as f64 * (y1 - y0) as f64 / (x1 - x0) as f64;
            let low = value.floor();
            let fraction = value - low;
            return (if fraction > 0.5 || (fraction == 0.5 && low as i32 % 2 != 0) {
                low + 1.0
            } else {
                low
            }) as i32;
        }
    }
    245
}
#[cfg(test)]
mod tests {
    #[test]
    fn python_vectors() {
        for line in include_str!("../../../oracle/brightness.tsv")
            .lines()
            .skip(1)
        {
            let (level, raw) = line.split_once('\t').unwrap();
            assert_eq!(
                super::panel_value(level.parse().unwrap()),
                raw.parse::<i32>().unwrap(),
                "{level}"
            );
        }
    }
}
