# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate the committed Rust brightness oracle from the Python implementation."""
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "src"))
from opos.display import panel_value


def vectors():
    return "level\traw\n" + "".join(f"{level}\t{panel_value(level)}\n" for level in range(-5, 301))


if __name__ == "__main__":
    Path(__file__).with_name("brightness.tsv").write_text(vectors(), encoding="utf-8")
