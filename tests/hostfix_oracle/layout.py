# SPDX-License-Identifier: GPL-3.0-or-later
r"""Host-only layout oracle for spec 02.

C1. The dossier gives two 1350x1800 panels with an 84 px hinge column between
    them, for a composed 2784x1800 output. The project has not measured
    these dimensions on the device. The accepted architecture uses phoc,
    with one output containing both panels and the hinge, or one 1350x1800
    output for a single panel.
C2. ASSUMED input syntax and schema. Use spec 01 posture C1's strict UTF-8
    JSON rules for every value, even in ignored fields. The root is an
    object. Name is a string or null and defaults to null. Outputs is a
    required array of exactly one object with integer width and height,
    in unrotated physical pixels, matching either output in C1.
    Posture is required and is one of closed, peek, book, tent, flat,
    folded-back, unknown. Ignore other root and output keys.
C3. ASSUMED options and coordinates. Policy is left, right or span.
    Absent and invalid policies select left and log "policy fallback to left".
    Left and right name the physical panels. Rotation is an integer in
    {0, 90, 180, 270}, default 0, clockwise from book with left on the
    left. The left panel moves to the top at 90, right at 180, bottom at
    270. Scale is an integer in {1, 2, 3}, default 1. Integers exclude
    booleans and floats. Divide rotated geometry by scale exactly.
    Visible_panel is left or right and defaults to left. Reject invalid
    rotation, scale and visible_panel even if the posture needs no geometry.
C4. ASSUMED layout. With the composed output in book or flat, use the
    requested panel or span the whole output for span. With the composed
    output in folded-back, tent or unknown, use the visible panel. In
    those cases log "visible panel defaults to left" if visible_panel was
    absent and "policy overridden by visible panel" if the effective
    policy selected any other area. For a single output, use the full
    output for every valid panel and policy and log "span on single output"
    for span.
C5. ASSUMED empty states take precedence over C4 for both output sizes.
    Closed returns no window and logs "closed". Peek is a stub while
    spec 06 is blocked. It returns no window and logs exactly one entry,
    "peek layout not specified", or "peek layout not specified; policy
    fallback to left" if the policy fell back.
C6. ASSUMED result. Return log, name, no_draw and windows. Each rectangle
    has integer x, y, width and height in logical pixels, measured from
    the top left of the rotated output. Return at most one window. No_draw
    contains exactly the hinge rectangle when the window spans it and is
    empty otherwise. Logs use only the fixed ASCII strings in C3-C5,
    in this order when applicable: policy fallback, visible panel default,
    then the layout decision. Peek uses its single entry from C5.
C7. ASSUMED command and serialization. Run python3 -m tests.hostfix_oracle
    layout FILE, with one path argument. Serialize the result as spec 01
    posture C10 serializes JSON: sorted keys, separators ',' and ':',
    ensure_ascii=True, allow_nan=False, lowercase Unicode escapes and one
    trailing LF. A missing, extra, unreadable or invalid input gives one
    ASCII stderr line and status 2 via the existing dispatcher.
    Spec 01 posture C11 and C12 also apply, with nesting depth and stderr
    wording unspecified.
"""

import json

from . import posture

PANEL_WIDTH = 1350
PANEL_HEIGHT = 1800
HINGE_WIDTH = 84
RIGHT_OFFSET = PANEL_WIDTH + HINGE_WIDTH
PAIR_WIDTH = RIGHT_OFFSET + PANEL_WIDTH

POSTURES = ("closed", "peek", "book", "tent", "flat", "folded-back", "unknown")
PANELS = ("left", "right")
POLICIES = (*PANELS, "span")

POLICY_FALLBACK = "policy fallback to left"
PEEK_STUB = "peek layout not specified"


def _output_width(outputs):
    if type(outputs) is not list or len(outputs) != 1 or type(outputs[0]) is not dict:
        raise ValueError("outputs must be an array containing one output object")
    width = outputs[0].get("width")
    height = outputs[0].get("height")
    if (
        type(width) is not int
        or type(height) is not int
        or width not in (PANEL_WIDTH, PAIR_WIDTH)
        or height != PANEL_HEIGHT
    ):
        raise ValueError("output must have integer dimensions 1350x1800 or 2784x1800")
    return width


def _strip(offset, width, output_width, rotation, scale):
    # These rectangles are full-height vertical strips before rotation.
    if rotation in (180, 270):
        offset = output_width - offset - width
    if rotation in (90, 270):
        x, y, width, height = 0, offset, PANEL_HEIGHT, width
    else:
        x, y, height = offset, 0, PANEL_HEIGHT
    return {"x": x // scale, "y": y // scale, "width": width // scale, "height": height // scale}


def _validate_input(data):
    if type(data) is not dict:
        raise ValueError("layout input must be an object")
    name = data.get("name")
    if name is not None and type(name) is not str:
        raise ValueError("name must be a string or null")
    output_width = _output_width(data.get("outputs"))
    pose = data.get("posture")
    if type(pose) is not str or pose not in POSTURES:
        raise ValueError("invalid posture")
    rotation = data.get("rotation", 0)
    if type(rotation) is not int or rotation not in (0, 90, 180, 270):
        raise ValueError("rotation must be 0, 90, 180 or 270")
    scale = data.get("scale", 1)
    if type(scale) is not int or scale not in (1, 2, 3):
        raise ValueError("scale must be 1, 2 or 3")
    panel = data.get("visible_panel", "left")
    if type(panel) is not str or panel not in PANELS:
        raise ValueError("visible_panel must be left or right")
    return name, output_width, pose, rotation, scale, panel


def decide_layout(data):
    """Return a layout for decoded JSON without modifying the input."""
    name, output_width, pose, rotation, scale, panel = _validate_input(data)
    policy = data.get("policy")
    if type(policy) is not str or policy not in POLICIES:
        policy = "left"
        log = [POLICY_FALLBACK]
    else:
        log = []
    result = {"log": log, "name": name, "no_draw": [], "windows": []}
    if pose == "peek":
        log[:] = [f"{PEEK_STUB}; {POLICY_FALLBACK}" if log else PEEK_STUB]
        return result
    if pose == "closed":
        log.append("closed")
        return result

    offset, width = 0, output_width
    if output_width == PANEL_WIDTH:
        if policy == "span":
            log.append("span on single output")
    else:
        if pose in ("folded-back", "tent", "unknown"):
            if "visible_panel" not in data:
                log.append("visible panel defaults to left")
            if policy != panel:
                log.append("policy overridden by visible panel")
            policy = panel
        if policy == "span":
            result["no_draw"].append(_strip(PANEL_WIDTH, HINGE_WIDTH, output_width, rotation, scale))
        else:
            offset, width = (0 if policy == "left" else RIGHT_OFFSET), PANEL_WIDTH
    result["windows"].append(_strip(offset, width, output_width, rotation, scale))
    return result


def run_cli(path):
    with open(path, encoding="utf-8") as source:
        data = json.load(
            source,
            object_pairs_hook=posture._unique_object,
            parse_constant=posture._reject_constant,
            parse_float=posture._finite_float,
            parse_int=posture._parse_int,
        )
    posture._validate_strings(data)
    return (
        json.dumps(decide_layout(data), sort_keys=True, separators=(",", ":"), ensure_ascii=True, allow_nan=False)
        + "\n"
    )
