# SPDX-License-Identifier: GPL-3.0-or-later
"""Contract tests for the spec 02 host-only layout oracle."""

import itertools
import json
import subprocess
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

from tests.hostfix_oracle import layout

REPO_ROOT = Path(__file__).resolve().parents[1]
FIXTURE_DIR = REPO_ROOT / "tests" / "fixtures" / "hostfix" / "layout"
POSTURES = ("closed", "peek", "book", "tent", "flat", "folded-back", "unknown")


def rect(x, y, width, height):
    return {"x": x, "y": y, "width": width, "height": height}


PANEL_RECTS = {
    0: {"left": rect(0, 0, 1350, 1800), "right": rect(1434, 0, 1350, 1800)},
    90: {"left": rect(0, 0, 1800, 1350), "right": rect(0, 1434, 1800, 1350)},
    180: {"left": rect(1434, 0, 1350, 1800), "right": rect(0, 0, 1350, 1800)},
    270: {"left": rect(0, 1434, 1800, 1350), "right": rect(0, 0, 1800, 1350)},
}


def request(width=2784, **fields):
    return {"outputs": [{"width": width, "height": 1800}], "posture": "book", "policy": "left", **fields}


class TestLayout(unittest.TestCase):
    def test_acceptance_1_portrait_pair_places_each_policy_inside_its_panel(self):
        left = json.loads(layout.run_cli(FIXTURE_DIR / "portrait-left.json"))
        right = json.loads(layout.run_cli(FIXTURE_DIR / "portrait-right.json"))
        (left_window,) = left["windows"]
        (right_window,) = right["windows"]
        self.assertEqual(left_window, rect(0, 0, 1350, 1800))
        self.assertEqual(right_window, rect(1434, 0, 1350, 1800))
        self.assertEqual(left["no_draw"], [])
        self.assertEqual(right["no_draw"], [])

    def test_acceptance_2_span_covers_both_panels_and_marks_the_hinge_no_draw(self):
        result = json.loads(layout.run_cli(FIXTURE_DIR / "portrait-span.json"))
        self.assertEqual(result["windows"], [rect(0, 0, 2784, 1800)])
        self.assertEqual(result["no_draw"], [rect(1350, 0, 84, 1800)])

    def test_acceptance_3_single_output_yields_a_full_rectangle(self):
        result = json.loads(layout.run_cli(FIXTURE_DIR / "single-output.json"))
        self.assertEqual(result["windows"], [rect(0, 0, 600, 450)])
        self.assertEqual(result["no_draw"], [])

    def test_acceptance_4_unknown_policy_falls_back_to_left_and_is_logged(self):
        result = json.loads(layout.run_cli(FIXTURE_DIR / "unknown-policy.json"))
        self.assertEqual(result["windows"], [rect(0, 0, 1350, 1800)])
        self.assertEqual(result["log"], ["policy fallback to left"])

    def test_fixtures_match_exact_output_bytes(self):
        paths = sorted(FIXTURE_DIR.glob("*.json"))
        self.assertTrue(paths)
        for path in paths:
            with self.subTest(fixture=path.name):
                fixture = json.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(layout.run_cli(path).encode("ascii"), fixture["expected_stdout"].encode("ascii"))

    def test_rotation_pins_both_physical_panels(self):
        for rotation, panels in PANEL_RECTS.items():
            for policy, expected in panels.items():
                with self.subTest(rotation=rotation, policy=policy):
                    result = layout.decide_layout(request(rotation=rotation, policy=policy))
                    self.assertEqual(result["windows"], [expected])

    def test_supported_input_matrix(self):
        for width, pose, policy, rotation, scale, panel_fields in itertools.product(
            (1350, 2784),
            POSTURES,
            ("left", "right", "span", "bad"),
            PANEL_RECTS,
            (1, 2, 3),
            ({}, {"visible_panel": "left"}, {"visible_panel": "right"}),
        ):
            data = request(width, posture=pose, policy=policy, rotation=rotation, scale=scale, **panel_fields)
            with self.subTest(data=data):
                unchanged = deepcopy(data)
                result = layout.decide_layout(data)
                self.assertEqual(result, layout.decide_layout(data))
                self.assertEqual(data, unchanged)
                span = width == 2784 and pose in ("book", "flat") and policy == "span"
                sideways = rotation in (90, 270)
                hinge = (
                    rect(0, 1350 // scale, 1800 // scale, 84 // scale)
                    if sideways
                    else rect(1350 // scale, 0, 84 // scale, 1800 // scale)
                )
                self.assertEqual(result["no_draw"], [hinge] if span else [])
                if pose in ("closed", "peek"):
                    self.assertEqual(result["windows"], [])
                    continue

                if width == 1350 or span:
                    out_width, out_height = (1800, width) if sideways else (width, 1800)
                    expected = rect(0, 0, out_width, out_height)
                else:
                    panel = panel_fields.get("visible_panel", "left")
                    if pose in ("book", "flat"):
                        panel = "right" if policy == "right" else "left"
                    expected = PANEL_RECTS[rotation][panel]
                self.assertEqual(result["windows"], [{key: value // scale for key, value in expected.items()}])

    def test_policy_fallback_for_absence_or_any_invalid_type(self):
        missing = request()
        del missing["policy"]
        for data in (missing, *(request(policy=value) for value in (None, False, 42, 2.5, [], {}, "LEFT"))):
            with self.subTest(data=data):
                self.assertEqual(
                    layout.decide_layout(data),
                    {
                        "log": ["policy fallback to left"],
                        "name": None,
                        "no_draw": [],
                        "windows": [rect(0, 0, 1350, 1800)],
                    },
                )

    def test_empty_postures_log_their_decision_with_or_without_policy_fallback(self):
        for pose, policy, expected in (
            ("closed", "span", ["closed"]),
            ("closed", None, ["policy fallback to left", "closed"]),
            ("peek", "span", ["peek layout not specified"]),
            ("peek", None, ["peek layout not specified; policy fallback to left"]),
        ):
            with self.subTest(pose=pose, policy=policy):
                result = layout.decide_layout(request(posture=pose, policy=policy))
                self.assertEqual(result, {"log": expected, "name": None, "no_draw": [], "windows": []})

    def test_visible_panel_logs(self):
        fallback = "policy fallback to left"
        default = "visible panel defaults to left"
        override = "policy overridden by visible panel"
        span = "span on single output"
        cases = (
            (None, "left", [default], []),
            (None, "right", [default, override], []),
            (None, "span", [default, override], [span]),
            (None, "bad", [fallback, default], [fallback]),
            ("left", "left", [], []),
            ("left", "right", [override], []),
            ("left", "span", [override], [span]),
            ("left", "bad", [fallback], [fallback]),
            ("right", "left", [override], []),
            ("right", "right", [], []),
            ("right", "span", [override], [span]),
            ("right", "bad", [fallback, override], [fallback]),
        )
        for pose, (visible, policy, pair_log, single_log) in itertools.product(
            ("tent", "folded-back", "unknown"), cases
        ):
            fields = {} if visible is None else {"visible_panel": visible}
            for width, expected in ((2784, pair_log), (1350, single_log)):
                data = request(width, posture=pose, policy=policy, **fields)
                with self.subTest(data=data):
                    self.assertEqual(layout.decide_layout(data)["log"], expected)

    def test_single_output_ignores_panel_placement(self):
        for policy, log in (("left", []), ("right", []), ("span", ["span on single output"])):
            with self.subTest(policy=policy):
                result = layout.decide_layout(
                    request(1350, posture="folded-back", policy=policy, visible_panel="right")
                )
                self.assertEqual(result, {"log": log, "name": None, "no_draw": [], "windows": [rect(0, 0, 1350, 1800)]})

    def test_rejects_invalid_schema(self):
        for data in (
            None,
            [],
            {},
            {"outputs": request()["outputs"]},
            request(name=2),
            request(outputs={}),
            request(outputs=[]),
            request(outputs=[{}, {}]),
            request(outputs=[None]),
            request(outputs=[{"width": 2784}]),
            request(outputs=[{"width": 2784, "height": 1800.0}]),
            request(outputs=[{"width": 2784, "height": 1799}]),
            request(outputs=[{"width": 1350, "height": 1801}]),
            request(outputs=[{"width": 2784.0, "height": 1800}]),
            request(outputs=[{"width": 1800, "height": 2784}]),
            request(outputs=[{"width": 2783, "height": 1800}]),
            request(posture="folded_back"),
            request(posture=[]),
            request(rotation=360),
            request(rotation=90.0),
            request(rotation=False),
            request(scale=4),
            request(scale=1.5),
            request(scale=True),
            request(posture="closed", visible_panel=None),
            request(1350, visible_panel="span"),
        ):
            with self.subTest(data=data), self.assertRaises(ValueError):
                layout.decide_layout(data)

    def test_empty_postures_reject_invalid_options(self):
        invalid = ({"rotation": 360}, {"scale": 4}, {"visible_panel": "span"})
        for width, pose, fields in itertools.product((1350, 2784), ("closed", "peek"), invalid):
            data = request(width, posture=pose, **fields)
            with self.subTest(data=data), self.assertRaises(ValueError):
                layout.decide_layout(data)


class TestLayoutCLI(unittest.TestCase):
    def setUp(self):
        self.directory = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def run_module(self, *args):
        return subprocess.run(
            [sys.executable, "-B", "-m", "tests.hostfix_oracle", "layout", *args],
            cwd=REPO_ROOT,
            capture_output=True,
            check=False,
            timeout=15,
        )

    def test_command_emits_exact_ascii_json(self):
        path = FIXTURE_DIR / "landscape-pair.json"
        expected = json.loads(path.read_text(encoding="utf-8"))["expected_stdout"].encode("ascii")
        result = self.run_module(str(path))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(result.stdout, expected)

    def test_command_failures_have_one_ascii_stderr_line(self):
        valid = str(FIXTURE_DIR / "portrait-left.json")
        malformed = self.directory / "malformed.json"
        malformed.write_bytes(b"\xff")
        invalid = self.directory / "invalid.json"
        invalid.write_text('{"posture":"book"}', encoding="utf-8")
        for args in (
            (),
            (valid, "extra"),
            (str(self.directory / "absent\nfile"),),
            (str(self.directory),),
            (str(malformed),),
            (str(invalid),),
        ):
            with self.subTest(args=args):
                result = self.run_module(*args)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                diagnostic = result.stderr.decode("ascii")
                self.assertTrue(diagnostic.endswith("\n"))
                self.assertEqual(len(diagnostic.splitlines()), 1)
                self.assertTrue(diagnostic.strip())

    def test_strict_json_applies_even_to_ignored_fields(self):
        path = self.directory / "strict.json"
        root = b'{"outputs":[{"width":2784,"height":1800}],"posture":"book","ignored":'
        for token in (
            b'{"duplicate":1,"duplicate":2}',
            b'"\\ud800"',
            b'{"\\udfff":42}',
            b"NaN",
            b"Infinity",
            b"-Infinity",
            b"1e400",
            b"9223372036854775808",
            b"-9223372036854775809",
            b'"\xff"',
        ):
            with self.subTest(token=token):
                path.write_bytes(root + token + b"}")
                with self.assertRaises(ValueError):
                    layout.run_cli(path)
        path.write_bytes(b"\xef\xbb\xbf" + root + b"null}")
        with self.assertRaises(ValueError):
            layout.run_cli(path)

    def test_json_ignores_extra_keys_and_preserves_canonical_name_escapes(self):
        path = self.directory / "name.json"
        path.write_text(
            r'{"name":"\ud83d\ude80/é\u007f\n\t\"\\","outputs":[{"width":1350,"height":1800,"extra":null}],'
            '"posture":"closed","policy":"left","ignored":[-9223372036854775808,9223372036854775807,1e-400]}',
            encoding="utf-8",
        )
        self.assertEqual(
            layout.run_cli(path).encode("ascii"),
            rb'{"log":["closed"],"name":"\ud83d\ude80/\u00e9\u007f\n\t\"\\","no_draw":[],"windows":[]}' b"\n",
        )
