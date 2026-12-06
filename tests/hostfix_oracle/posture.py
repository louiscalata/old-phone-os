# SPDX-License-Identifier: GPL-3.0-or-later
r"""Host-only posture oracle for spec 01.

C1. Trace text is strict UTF-8 JSON without a BOM. At any depth, reject
    duplicate keys, unpaired surrogate escapes, NaN, Infinity, -Infinity,
    and integer tokens outside [-2**63, 2**63-1]. Valid surrogate pairs and raw
    astral characters are allowed. -0 is 0. Before other rules, round tokens
    with a fraction or exponent to the nearest binary64 value, ties to even.
    Underflow to zero preserves its sign. Reject overflow to infinity.
C2. The root is an object. The name is a string or null, with absent
    meaning null. The required samples field is an array of objects and
    may be empty. Reject other shapes. Ignore other root and sample keys
    with any JSON value allowed by C1.
C3. Each sample requires a t_ms of type exactly int in [-2**63, 2**63-1]. Reject
    bools, floats, strings and other invalid t_ms values before output.
    Subclasses are invalid. An invalid t_ms gives unknown in classify and
    raises ValueError in replay.
    Preserve input order, allowing repeated and decreasing timestamps.
C4. sample_t_ms defaults to t_ms only when absent. Its type must be exactly int,
    excluding bool and subclasses. For classify, an invalid i64 value
    (including an out-of-range integer), a future time, or an age over 500 ms
    gives unknown. Compute age with exact integer arithmetic.
C5. Angle must have type exactly int or exactly float (excluding bool and
    subclasses), be finite and be in [0, 360]. For classify, other values,
    including integers outside signed 64-bit range, and absent angles give unknown.
    By C1, the angle 360.00000000000000001 is accepted and 360.0000000000001 gives unknown.
C6. Both hall_closed and hall_folded must be booleans. Absent, null,
    numbers, strings, or both true give unknown.
C7. classify returns unknown for C3 to C6 failures. With hall_closed true,
    angles < 15 give closed and all others give unknown. With hall_folded true,
    angles >= 195 give folded-back and all others give unknown. Both are ASSUMED
    hard thresholds that take priority over memory and the angle bands.
    Use the angle bands only when both halls are false:
    closed [0,10) reads as peek, peek [10,60), book [60,175),
    flat [175,200), and high [200,360] reads as tent.
C8. classify uses previous only if its type is exactly str and its value is
    peek, book, flat or tent. All other values, including str subclasses and
    objects that equal everything, give no memory and never raise. Hold the
    previous peek, book or flat within [low-5, high+5) of its
    band and tent within [195,360]. Closed and folded-back have no hold
    band. PostureTracker.update(sample) returns classify(sample, memory) and
    stores that posture as memory, clearing memory if it is unknown.
    reset() clears memory and returns unknown. current() returns memory or
    unknown if it is clear.
C9. replay validates sample objects and t_ms before producing a list of
    {posture, t_ms} transitions. The first sample always contributes a
    transition, then only posture changes do. Each transition uses the
    sample's t_ms rather than sample_t_ms. A sample object has type exactly
    dict. A non-object sample gives unknown in classify and raises ValueError
    in replay and load_trace. For a dict with exact str keys, classify never
    raises for any values, including objects with unusual comparison methods.
    For a dict sample, every promise in C3 to C9 requires all keys to be
    exact str. A dict with any other kind of key is outside those promises
    because a key object can make the lookup itself raise.
    replay starts with no memory and applies the memory rule of C8 to every
    sample: after a sample its posture is the memory, cleared when it is unknown.
C10. Output one JSON line with current, name and transitions, sorted keys,
     separators ',' and ':', allow_nan=False and one trailing LF. Escape quote,
     backslash, backspace, form feed, newline, carriage return and tab as
     \", \\, \b, \f, \n, \r and \t. Keep slash literal. Escape all other
     characters outside 0x20 to 0x7e, including DEL, as \uXXXX with lowercase
     hex, using a UTF-16 surrogate pair for astral characters. Current is the
     last posture or unknown with no samples. With no path, name is no-sensors,
     transitions is empty, and current is unknown.
C11. This clause covers an ordinary run of the standalone command once main()
     runs, with no signal sent to the process. The interpreter ignores SIGPIPE
     and SIGXFSZ at start, so they do not count as signals sent to the process.
     A port must ignore both. A write that fails with EPIPE or EFBIG is a failed
     descriptor write and status 2 applies.
     An ordinary run is python3 -m tests.hostfix_oracle ... with the package importable.
     It may use -B and -u and set PYTHONPATH to the repository root (as the tests do),
     PYTHONIOENCODING, LC_ALL or PYTHONUTF8. It may set PYTHONCOERCECLOCALE to a value
     other than warn. -i or PYTHONINSPECT, -v or PYTHONVERBOSE, -X importtime or
     PYTHONPROFILEIMPORTTIME, and PYTHONCOERCECLOCALE=warn are measured to break this
     contract. Every other interpreter option and PYTHON* variable is unspecified.
     Outside an ordinary run, the interpreter determines the exit status and
     whether stderr has one line.
     A port need not match either. If the interpreter cannot start the command
     (for example, because a standard descriptor is open on a directory or the
     package is hidden from the import path), the interpreter determines the exit
     status and this clause does not apply.
     The standalone command python3 -m tests.hostfix_oracle writes the entire
     success line as ASCII bytes to descriptor 1 or reports failure. It exits
     with status 2 on failure, including invalid UTF-8 or JSON, an unreadable
     path, a C1 to C3 violation, a missing or unknown command, an extra argument
     or a failed or unavailable descriptor 1. Stdout holds only bytes already
     written on failure. If a descriptor takes only part of an output before
     refusing further writes, it keeps the bytes it took and status 2 still
     applies. When descriptor 2 takes the entire diagnostic, it gets one ASCII
     line ending in LF with no LF, CR, VT, FF, FS, GS, RS, NEL, U+2028 or U+2029
     before it. If descriptor 2 is unavailable or a write to it fails, status 2
     still applies and no line is promised.
     The argument after the command is the path verbatim: "-", "--" and any
     text that starts with "-" are file names, never options or stdin.
     The path is opened and read as given, and a path that blocks or never ends
     (a FIFO with no writer or a device such as /dev/zero) is outside this clause.
     A descriptor 1 or 2 that blocks (a full pipe whose reader never reads,
     for example) is outside this clause. An in-process caller of main() owns
     its streams and gets SystemExit(2) on failure.
C12. Nesting depth and stderr wording are unspecified. Depth failures follow C11.
"""

import json
import math

STALE_MS = 500  # ASSUMED from spec
HYST_DEG = 5  # ASSUMED hysteresis to avoid jitter
ANGLE_MIN_DEG = 0  # ASSUMED minimum angle

BANDS = {
    "closed": (ANGLE_MIN_DEG, 10),
    "peek": (10, 60),
    "book": (60, 175),
    "flat": (175, 200),
}  # ASSUMED bands from spec

HIGH_LOW_DEG = 200  # ASSUMED lower bound of high band
HIGH_HIGH_DEG = 360  # ASSUMED maximum angle
# ASSUMED hard thresholds because a hall assertion takes priority over angle-band memory.
HALL_CLOSED_MAX_DEG = 15
HALL_FOLDED_MIN_DEG = 195
TENT_KEEP_MIN_DEG = 195  # ASSUMED minimum angle to keep tent

_I64_MIN = -(2**63)
_I64_MAX = 2**63 - 1

PEEK_REFERENCE = {
    "status": "BLOCKED",
    "reason": "spec 06 needs the owner's approval to pose the Duo; no peek golden data exists",
}


def _get_band(angle):
    for name, (low, high) in BANDS.items():
        if low <= angle < high:
            return name
    if HIGH_LOW_DEG <= angle <= HIGH_HIGH_DEG:
        return "high"
    return None


def _band_with_hysteresis(angle, previous):
    if previous in ("peek", "book", "flat"):
        low, high = BANDS[previous]
        if low - HYST_DEG <= angle < high + HYST_DEG:
            return previous
    if previous == "tent":
        if TENT_KEEP_MIN_DEG <= angle <= HIGH_HIGH_DEG:
            return "tent"
    return _get_band(angle)


def _is_i64(value):
    return type(value) is int and _I64_MIN <= value <= _I64_MAX


def _is_fresh(sample):
    t_ms = sample.get("t_ms")
    sample_t_ms = sample.get("sample_t_ms", t_ms)
    return _is_i64(t_ms) and _is_i64(sample_t_ms) and 0 <= t_ms - sample_t_ms <= STALE_MS


def _is_angle(angle):
    return (type(angle) is int or type(angle) is float) and ANGLE_MIN_DEG <= angle <= HIGH_HIGH_DEG


def classify(sample, previous):
    if type(sample) is not dict or not _is_fresh(sample):
        return "unknown"

    angle = sample.get("angle")
    if not _is_angle(angle):
        return "unknown"

    hall_closed = sample.get("hall_closed")
    hall_folded = sample.get("hall_folded")
    if type(hall_closed) is not bool or type(hall_folded) is not bool:
        return "unknown"
    if hall_closed and hall_folded:
        return "unknown"

    if hall_closed:
        return "closed" if angle < HALL_CLOSED_MAX_DEG else "unknown"
    if hall_folded:
        return "folded-back" if angle >= HALL_FOLDED_MIN_DEG else "unknown"

    band_key = _band_with_hysteresis(angle, previous if type(previous) is str else None)
    if band_key is None:
        return "unknown"
    if band_key == "closed":
        return "peek"
    if band_key == "high":
        return "tent"
    return band_key


def _require_sample_object(sample, index):
    if type(sample) is not dict:
        raise ValueError(f"samples[{index}] must be an object")


def replay(samples):
    samples = list(samples)
    for index, sample in enumerate(samples):
        _require_sample_object(sample, index)
        if not _is_i64(sample.get("t_ms")):
            raise ValueError(f"samples[{index}].t_ms must be a signed 64-bit integer")

    prev = None
    transitions = []
    for sample in samples:
        posture = classify(sample, prev)
        if not transitions or posture != transitions[-1]["posture"]:
            transitions.append({"t_ms": sample["t_ms"], "posture": posture})
        prev = None if posture == "unknown" else posture
    return transitions


class PostureTracker:
    def __init__(self):
        self._prev = None

    def current(self):
        return self._prev if self._prev is not None else "unknown"

    def update(self, sample):
        posture = classify(sample, self._prev)
        self._prev = None if posture == "unknown" else posture
        return posture

    def reset(self):
        self._prev = None
        return "unknown"


def _unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate object key: {key!r}")
        obj[key] = value
    return obj


def _reject_constant(value):
    raise ValueError(f"invalid JSON constant: {value}")


def _finite_float(value):
    number = float(value)
    if not math.isfinite(number):
        raise ValueError("JSON number overflows to infinity")
    return number


def _parse_int(value):
    # Bound conversion so Python's configurable decimal digit limit cannot apply.
    max_chars = 20 if value.startswith("-") else 19
    if len(value) <= max_chars:
        number = int(value)
        if _is_i64(number):
            return number
    raise ValueError("JSON integer must be a signed 64-bit integer")


def _validate_strings(value):
    # The decoder combines valid pairs. Strict UTF-8 encoding rejects any leftover surrogate.
    if type(value) is str:
        value.encode("utf-8")
    elif type(value) is dict:
        for key, item in value.items():
            key.encode("utf-8")
            _validate_strings(item)
    elif type(value) is list:
        for item in value:
            _validate_strings(item)


def load_trace(path):
    with open(path, encoding="utf-8") as trace:
        data = json.load(
            trace,
            object_pairs_hook=_unique_object,
            parse_constant=_reject_constant,
            parse_float=_finite_float,
            parse_int=_parse_int,
        )
    _validate_strings(data)
    if type(data) is not dict:
        raise ValueError("trace must be an object")
    name = data.get("name")
    if name is not None and type(name) is not str:
        raise ValueError("name must be a string or null")
    samples = data.get("samples")
    if type(samples) is not list:
        raise ValueError("samples must be an array")
    for index, sample in enumerate(samples):
        _require_sample_object(sample, index)
    return name, samples


def run_cli(path=None):
    if path is None:
        name, transitions = "no-sensors", []
    else:
        name, samples = load_trace(path)
        transitions = replay(samples)
    current = transitions[-1]["posture"] if transitions else "unknown"
    out_obj = {"current": current, "name": name, "transitions": transitions}
    return json.dumps(out_obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True, allow_nan=False) + "\n"
