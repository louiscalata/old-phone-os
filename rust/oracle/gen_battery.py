# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate battery percentages/errors from synthetic trees using the Python oracle."""

import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "src"))
from opos.hw.battery import read_duo_gauges  # noqa: E402

# Gauge encoding: now,full,status,present,stale; '-' omits a file, 'absent' omits a gauge.
# Status/degraded are Settings-spec expectations, not outputs of the Python oracle.
CASES = (
    ("weighted", "1382000,2764000,Charging,1,0", "756000,756000,Full,1,0", "Charging", False),
    ("round_down", "50,100,Discharging,1,0", "225,300,Discharging,1,0", "Discharging", False),
    ("both_full", "100,100,Full,1,0", "100,100,Full,1,0", "Full", False),
    ("missing_directory", "50,100,Discharging,1,0", "absent", "Discharging", True),
    ("lone_full", "100,100,Full,1,0", "absent", "Unknown", True),
    ("not_present", "100,100,Full,1,0", "50,100,Full,0,0", "Unknown", True),
    ("missing_full", "50,100,Discharging,1,0", "50,-,Full,1,0", "Discharging", True),
    ("unreadable_full", "100,100,Full,1,0", "50,invalid,Full,1,0", "Unknown", True),
    ("missing_now", "50,100,Discharging,1,0", "-,100,Discharging,1,0", "Discharging", True),
    ("unreadable_now", "50,100,Discharging,1,0", "invalid,300,Discharging,1,0", "Discharging", True),
    ("zero_full", "50,100,Discharging,1,0", "100,0,Unknown,1,0", "Discharging", True),
    ("clamp", "200,100,Unknown,1,0", "100,100,Unknown,1,0", "Unknown", False),
    ("stale", "50,100,Discharging,1,1", "50,100,Discharging,1,0", "Discharging", True),
    ("missing_status", "50,100,-,1,0", "50,100,Unknown,1,0", "Unknown", True),
    ("no_now", "-,100,Full,1,0", "-,100,Full,1,0", "-", True),
    ("no_positive_full", "0,0,Full,1,0", "0,0,Full,1,0", "-", True),
    ("empty", "absent", "absent", "-", True),
)


def vectors():
    rows = ["# SPDX-License-Identifier: GPL-3.0-or-later\n", "case\tgauge0\tgauge1\tlevel\terror\tstatus\tdegraded\n"]
    for name, gauge0, gauge1, status, degraded in CASES:
        with tempfile.TemporaryDirectory() as root:
            for index, gauge in enumerate((gauge0, gauge1)):
                if gauge == "absent":
                    continue
                path = Path(root) / "sys/class/power_supply" / f"bq27742-example{index}"
                path.mkdir(parents=True)
                (path / "type").write_text("Battery", encoding="utf-8")
                for field, value in zip(
                    ("charge_now", "charge_full", "status", "present", "stale"), gauge.split(","), strict=True
                ):
                    if field == "charge_full" and value == "invalid":
                        (path / field).mkdir()
                    elif value != "-":
                        (path / field).write_text(value, encoding="utf-8")
            result = read_duo_gauges(root)
        level = str(result["capacity_pct"]) if result else "-"
        error = "-" if result else "NoValidChargePairs"
        rows.append(f"{name}\t{gauge0}\t{gauge1}\t{level}\t{error}\t{status}\t{str(degraded).lower()}\n")
    return "".join(rows)


if __name__ == "__main__":
    Path(__file__).with_name("battery.tsv").write_text(vectors(), encoding="utf-8")
