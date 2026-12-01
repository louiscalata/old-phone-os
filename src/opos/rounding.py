# SPDX-License-Identifier: GPL-3.0-or-later
"""Rounding helpers for displayed numeric values."""

import math


def round_half_up(value):
    """Round a finite value to the nearest integer, with exact halves away from zero."""
    if not math.isfinite(value):
        raise ValueError("value must be finite")
    return math.floor(value + 0.5) if value >= 0 else math.ceil(value - 0.5)
