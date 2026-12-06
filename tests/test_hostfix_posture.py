# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for the spec 01 posture oracle."""

import json
import math
import os
import subprocess
import sys
import tempfile
import unittest
from collections import OrderedDict
from pathlib import Path
from unittest.mock import ANY, Mock, call, patch

from tests.hostfix_oracle import __main__ as cli
from tests.hostfix_oracle import posture

REPO_ROOT = Path(__file__).resolve().parents[1]
FIXTURE_DIR = REPO_ROOT / "tests" / "fixtures" / "hostfix" / "posture"
I64_MIN = -(2**63)
I64_MAX = 2**63 - 1
BAD_TIMESTAMP_TYPES = (None, True, 1.5, "7")
BAD_TIMESTAMPS = (*BAD_TIMESTAMP_TYPES, I64_MAX + 1, I64_MIN - 1)
NO_SENSORS = '{"current":"unknown","name":"no-sensors","transitions":[]}\n'


def load_fixture(name):
    with (FIXTURE_DIR / name).open(encoding="utf-8") as fixture:
        return json.load(fixture)


def sample(angle=90, t_ms=0, **fields):
    return {"t_ms": t_ms, "angle": angle, "hall_closed": False, "hall_folded": False, **fields}


class TestPostureClassifier(unittest.TestCase):
    def test_three_runs_identical(self):
        for name in ("closed-to-flat.json", "flat-to-tent.json", "flat-to-folded-back.json"):
            with self.subTest(fixture=name):
                data = load_fixture(name)
                runs = [posture.replay(data["samples"]) for _ in range(3)]
                self.assertEqual(runs, [data["expected_transitions"]] * 3)

    def test_fixtures_replay_matches_expected(self):
        fixtures = sorted(FIXTURE_DIR.glob("*.json"))
        self.assertTrue(fixtures)
        for path in fixtures:
            with self.subTest(fixture=path.name):
                _, samples = posture.load_trace(path)
                data = load_fixture(path.name)
                transitions = posture.replay(samples)
                self.assertEqual(transitions, data["expected_transitions"])
                self.assertEqual([event["posture"] for event in transitions], data["expected_sequence"])
                self.assertEqual(data["origin"], "synthetic")

    def test_angles_without_hall_assertion(self):
        cases = {
            "peek": (0, 9.99, 10, 14.99, 15, 59.99),
            "book": (60, 174.99),
            "flat": (175, 194.99, 195, 199.99),
            "tent": (200, 360),
            "unknown": (
                -0.001,
                360.001,
                float("inf"),
                -float("inf"),
                float("nan"),
                10**400,
                I64_MIN - 1,
                I64_MAX + 1,
                None,
                True,
                False,
                "90",
            ),
        }
        for expected, angles in cases.items():
            for angle in angles:
                with self.subTest(angle=angle, expected=expected):
                    self.assertEqual(posture.classify(sample(angle), None), expected)

    def test_hall_states(self):
        cases = (
            (sample(-1e-9, hall_closed=True), "unknown"),
            (sample(-0.0, hall_closed=True), "closed"),
            (sample(14.99, hall_closed=True), "closed"),
            (sample(15, hall_closed=True), "unknown"),
            (sample(90, hall_closed=True), "unknown"),
            (sample(194.99, hall_folded=True), "unknown"),
            (sample(195, hall_folded=True), "folded-back"),
            (sample(360, hall_folded=True), "folded-back"),
            (sample(360.0000000000001, hall_folded=True), "unknown"),
            (sample(90, hall_closed=True, hall_folded=True), "unknown"),
            (sample(True, hall_closed=True), "unknown"),
            (sample(13, t_ms=600, sample_t_ms=99, hall_closed=True), "unknown"),
        )
        for data, expected in cases:
            with self.subTest(data=data):
                self.assertEqual(posture.classify(data, None), expected)
        for key in ("hall_closed", "hall_folded"):
            for value in (0, 1, "true", None):
                with self.subTest(key=key, value=value):
                    self.assertEqual(posture.classify(sample(**{key: value}), None), "unknown")

    def test_hall_assertions_require_fresh_samples(self):
        times = ((0, 0, True), (500, 0, True), (501, 0, False), (0, 1, False), (0, None, False))
        for hall, angle, fresh_posture in (("hall_folded", 200, "folded-back"), ("hall_closed", 5, "closed")):
            for t_ms, sample_t_ms, fresh in times:
                with self.subTest(hall=hall, t_ms=t_ms, sample_t_ms=sample_t_ms):
                    data = sample(angle, t_ms, sample_t_ms=sample_t_ms, **{hall: True})
                    self.assertEqual(posture.classify(data, None), fresh_posture if fresh else "unknown")

    def test_missing_fields_and_non_objects(self):
        for key in ("angle", "hall_closed", "hall_folded", "t_ms"):
            with self.subTest(key=key):
                data = sample()
                del data[key]
                self.assertEqual(posture.classify(data, None), "unknown")
        for non_object in (None, [], 42, "sample", object()):
            with self.subTest(data=non_object):
                self.assertEqual(posture.classify(non_object, None), "unknown")

    def test_invalid_hall_types_and_presence(self):
        cases = (
            (5, {"hall_closed": True, "hall_folded": None}),
            (5, {"hall_closed": True}),
            (200, {"hall_closed": None, "hall_folded": True}),
            (200, {"hall_folded": True}),
            (5, {"hall_closed": 1, "hall_folded": False}),
            (5, {"hall_closed": False, "hall_folded": "x"}),
        )
        for angle, halls in cases:
            with self.subTest(angle=angle, halls=halls):
                self.assertEqual(posture.classify({"t_ms": 0, "angle": angle, **halls}, None), "unknown")

    def test_both_halls_true(self):
        for angle in (5, 100, 200):
            with self.subTest(angle=angle):
                self.assertEqual(posture.classify(sample(angle, hall_closed=True, hall_folded=True), None), "unknown")
        for previous in ("peek", "book", "flat", "tent", "closed", "folded-back"):
            for angle in (5, 100, 200):
                with self.subTest(previous=previous, angle=angle):
                    data = sample(angle, hall_closed=True, hall_folded=True)
                    self.assertEqual(posture.classify(data, previous), "unknown")

    def test_hold_band_edges(self):
        cases = {
            "peek": [(4.99, "peek"), (5, "peek"), (64.99, "peek"), (65, "book")],
            "book": [(54.99, "peek"), (55, "book"), (179.99, "book"), (180, "flat")],
            "flat": [(169.99, "book"), (170, "flat"), (204.99, "flat"), (205, "tent")],
            "tent": [(194.99, "flat"), (195, "tent"), (197, "tent"), (360, "tent"), (360.01, "unknown")],
            "closed": [(7, "peek"), (12, "peek"), (57, "peek")],
            "folded-back": [(197, "flat")],
            "unknown": [(57, "peek")],
        }
        for previous, angles in cases.items():
            for angle, expected in angles:
                with self.subTest(previous=previous, angle=angle):
                    self.assertEqual(posture.classify(sample(angle), previous), expected)

    def test_invalid_previous_has_no_memory(self):
        class Previous(str):
            pass

        for previous in (Previous("book"), ANY, 123, ["book"], "closed", "unknown"):
            for angle, expected in ((57, "peek"), (90, "book")):
                with self.subTest(previous=previous, angle=angle):
                    self.assertEqual(posture.classify(sample(angle), previous), expected)

        for band, angle, expected in (
            ("peek", 63, "book"),
            ("book", 57, "peek"),
            ("flat", 172, "book"),
            ("tent", 197, "flat"),
        ):
            for previous in (band.upper(), band.capitalize(), f" {band}", f"{band} "):
                with self.subTest(previous=previous, angle=angle):
                    self.assertEqual(posture.classify(sample(angle), previous), expected)

    def test_tracker_holds_and_clears_memory(self):
        fresh = posture.PostureTracker()
        self.assertEqual(fresh.current(), "unknown")
        self.assertEqual(fresh.update(sample(57)), "peek")
        self.assertEqual(fresh.current(), "peek")
        for clear in ("reset", "unknown sample"):
            with self.subTest(clear=clear):
                tracker = posture.PostureTracker()
                self.assertEqual(tracker.current(), "unknown")
                for angle in (90, 57):
                    self.assertEqual(tracker.update(sample(angle)), "book")
                    self.assertEqual(tracker.current(), "book")
                if clear == "reset":
                    self.assertEqual(tracker.reset(), "unknown")
                else:
                    self.assertEqual(tracker.update(sample(t_ms=600, sample_t_ms=99)), "unknown")
                self.assertEqual(tracker.current(), "unknown")
                self.assertEqual(tracker.update(sample(57, t_ms=700)), "peek")
                self.assertEqual(tracker.current(), "peek")

        for asserted, remembered, next_sample, expected in (
            (sample(5, hall_closed=True), "closed", sample(7), "peek"),
            (sample(200, hall_folded=True), "folded-back", sample(197), "flat"),
        ):
            with self.subTest(remembered=remembered):
                tracker = posture.PostureTracker()
                self.assertEqual(tracker.update(asserted), remembered)
                self.assertEqual(tracker.current(), remembered)
                self.assertEqual(tracker.update(next_sample), expected)

    def assert_tracker_updates(self, samples, expected):
        tracker = posture.PostureTracker()
        self.assertEqual(tracker.current(), "unknown")
        for data, expected_posture in zip(samples, expected, strict=True):
            self.assertEqual(tracker.update(data), expected_posture)
            self.assertEqual(tracker.current(), expected_posture)

    def test_tracker_and_replay_remember_angle_bands(self):
        probes = (57, 63, 172, 197, 202)
        for angle, expected in zip(probes, ("peek", "book", "book", "flat", "tent"), strict=True):
            with self.subTest(angle=angle):
                samples = [sample(angle, t_ms=1)]
                self.assert_tracker_updates(samples, [expected])
                self.assertEqual(posture.replay(samples), [{"t_ms": 1, "posture": expected}])

        cases = (
            (30, "peek", ("peek", "peek", "book", "flat", "tent")),
            (90, "book", ("book", "book", "book", "flat", "tent")),
            (180, "flat", ("peek", "book", "flat", "flat", "flat")),
            (220, "tent", ("peek", "book", "book", "tent", "tent")),
        )
        for seed, remembered, expected_probes in cases:
            for angle, expected in zip(probes, expected_probes, strict=True):
                with self.subTest(previous=remembered, angle=angle):
                    samples = [sample(seed), sample(angle, t_ms=1)]
                    self.assert_tracker_updates(samples, [remembered, expected])
                    transitions = [{"t_ms": 0, "posture": remembered}]
                    if expected != remembered:
                        transitions.append({"t_ms": 1, "posture": expected})
                    self.assertEqual(posture.replay(samples), transitions)

    def test_tracker_and_replay_replace_memory_with_asserted_hall(self):
        cases = (
            (30, "peek", 63, "book"),
            (90, "book", 57, "peek"),
            (180, "flat", 172, "book"),
            (220, "tent", 197, "flat"),
        )
        halls = (
            (sample(5, t_ms=1, hall_closed=True), "closed"),
            (sample(200, t_ms=1, hall_folded=True), "folded-back"),
        )
        for seed, remembered, probe, expected in cases:
            for assertion, hall_posture in halls:
                with self.subTest(previous=remembered, hall=hall_posture):
                    samples = [sample(seed), assertion, sample(probe, t_ms=2)]
                    self.assert_tracker_updates(samples, [remembered, hall_posture, expected])
                    self.assertEqual(
                        posture.replay(samples),
                        [
                            {"t_ms": 0, "posture": remembered},
                            {"t_ms": 1, "posture": hall_posture},
                            {"t_ms": 2, "posture": expected},
                        ],
                    )

    def test_tracker_clears_memory_after_hall_conflict(self):
        conflict = sample(5, t_ms=1, hall_closed=True, hall_folded=True)
        self.assert_tracker_updates([conflict], ["unknown"])
        cases = (
            (sample(30), "peek", 63, "book"),
            (sample(90), "book", 57, "peek"),
            (sample(180), "flat", 172, "book"),
            (sample(220), "tent", 197, "flat"),
            (sample(5, hall_closed=True), "closed", 57, "peek"),
            (sample(200, hall_folded=True), "folded-back", 197, "flat"),
        )
        for seed, remembered, probe, expected in cases:
            with self.subTest(previous=remembered):
                self.assert_tracker_updates([seed, conflict, sample(probe, t_ms=2)], [remembered, "unknown", expected])

    def test_rejected_hall_assertions_clear_memory(self):
        for hall in ("hall_closed", "hall_folded"):
            with self.subTest(hall=hall):
                samples = [sample(90, t_ms=0), sample(90, t_ms=100, **{hall: True}), sample(57, t_ms=200)]
                tracker = posture.PostureTracker()
                self.assertEqual([tracker.update(data) for data in samples], ["book", "unknown", "peek"])
                self.assertEqual(tracker.current(), "peek")
                self.assertEqual(
                    posture.replay(samples),
                    [
                        {"posture": "book", "t_ms": 0},
                        {"posture": "unknown", "t_ms": 100},
                        {"posture": "peek", "t_ms": 200},
                    ],
                )

    def test_classify_ignores_unusual_comparisons(self):
        class RaisingEquality(type):
            def __eq__(cls, other):
                raise RuntimeError("metaclass equality called")

        class Value(metaclass=RaisingEquality):
            def __eq__(self, other):
                raise RuntimeError("value equality called")

        class IntAngle(int):
            pass

        class FloatAngle(float):
            pass

        class RaisingComparison:
            def compare(self, other):
                raise RuntimeError("numeric comparison called")

            __eq__ = __ne__ = __lt__ = __le__ = __gt__ = __ge__ = compare

        class RaisingFloat(RaisingComparison, float):
            pass

        class RaisingInt(RaisingComparison, int):
            pass

        value = Value()
        for field in ("angle", "hall_closed", "hall_folded", "t_ms", "sample_t_ms"):
            with self.subTest(field=field):
                self.assertEqual(posture.classify(sample(**{field: value}), None), "unknown")
        self.assertEqual(posture.classify(sample(57), value), "peek")
        for angle, expected in (
            (IntAngle(90), "unknown"),
            (FloatAngle(90), "unknown"),
            (RaisingFloat(90), "unknown"),
            (90.0, "book"),
        ):
            with self.subTest(angle_type=type(angle).__name__):
                self.assertEqual(posture.classify(sample(angle), None), expected)

        invalid_time = RaisingInt(0)
        for field, data in (
            ("t_ms", sample(t_ms=invalid_time, sample_t_ms=0)),
            ("sample_t_ms", sample(sample_t_ms=invalid_time)),
        ):
            with self.subTest(field=field):
                self.assertEqual(posture.classify(data, None), "unknown")
        with self.assertRaises(ValueError):
            posture.replay([sample(t_ms=invalid_time)])

    def test_timestamps(self):
        for key in ("t_ms", "sample_t_ms"):
            for value in BAD_TIMESTAMPS:
                with self.subTest(key=key, value=value):
                    self.assertEqual(posture.classify(sample(**{key: value}), None), "unknown")

        cases = (
            (sample(t_ms=600), "book"),
            (sample(t_ms=600, sample_t_ms=100), "book"),
            (sample(t_ms=600, sample_t_ms=99), "unknown"),
            (sample(t_ms=600, sample_t_ms=601), "unknown"),
            (sample(t_ms=I64_MIN, sample_t_ms=I64_MIN), "book"),
            (sample(t_ms=I64_MIN + 500, sample_t_ms=I64_MIN), "book"),
            (sample(t_ms=I64_MIN + 501, sample_t_ms=I64_MIN), "unknown"),
            (sample(t_ms=I64_MIN, sample_t_ms=I64_MIN + 1), "unknown"),
            (sample(t_ms=I64_MIN, sample_t_ms=I64_MIN - 1), "unknown"),
            (sample(t_ms=I64_MAX + 1, sample_t_ms=I64_MAX - 99), "unknown"),
            (sample(t_ms=I64_MAX, sample_t_ms=I64_MAX - 500), "book"),
            (sample(t_ms=I64_MAX, sample_t_ms=I64_MAX - 501), "unknown"),
            (sample(t_ms=I64_MAX - 1, sample_t_ms=I64_MAX), "unknown"),
            (sample(t_ms=I64_MAX, sample_t_ms=I64_MIN), "unknown"),
            (sample(t_ms=I64_MIN, sample_t_ms=I64_MAX), "unknown"),
        )
        for data, expected in cases:
            with self.subTest(data=data):
                self.assertEqual(posture.classify(data, None), expected)

        self.assertEqual(posture.PostureTracker().update(sample(t_ms=I64_MIN, sample_t_ms=I64_MIN - 1)), "unknown")
        with self.assertRaises(ValueError):
            posture.replay([sample(t_ms=I64_MAX + 1, sample_t_ms=I64_MAX - 99)])

    def test_invalid_timestamps_with_explicit_sample_time(self):
        for value in BAD_TIMESTAMPS:
            with self.subTest(t_ms=value):
                self.assertEqual(posture.classify(sample(t_ms=value, sample_t_ms=0), None), "unknown")

    def test_classify_rejects_integer_valued_float_timestamps(self):
        for value in (0.0, -0.0, 1.0, 100.0):
            for data in (sample(t_ms=value, sample_t_ms=0), sample(t_ms=100, sample_t_ms=value)):
                with self.subTest(data=data):
                    self.assertEqual(posture.classify(data, None), "unknown")

    def test_replay_keeps_input_order(self):
        self.assertEqual(
            posture.replay([sample(t_ms=time) for time in (0, 100000, 50)]), [{"posture": "book", "t_ms": 0}]
        )
        samples = [sample(90, 10), sample(220, 4), sample(57, 4)]
        self.assertEqual(
            posture.replay(iter(samples)),
            [{"posture": "book", "t_ms": 10}, {"posture": "tent", "t_ms": 4}, {"posture": "peek", "t_ms": 4}],
        )

    def test_replay_rejects_invalid_samples_before_classifying(self):
        missing_time = sample()
        del missing_time["t_ms"]
        invalid_times = [missing_time, *(sample(t_ms=value) for value in BAD_TIMESTAMPS)]
        cases = [(entry, r"\.t_ms must be a signed 64-bit integer") for entry in invalid_times]
        cases.append((None, " must be an object"))
        for invalid, rule in cases:
            for position in range(3):
                with self.subTest(invalid=invalid, position=position):
                    samples = [sample(), sample(None)]
                    samples.insert(position, invalid)
                    with patch.object(posture, "classify", wraps=posture.classify) as classify:
                        with self.assertRaisesRegex(ValueError, rf"samples\[{position}\]{rule}"):
                            posture.replay(samples)
                        classify.assert_not_called()

    def test_first_unknown_is_a_transition(self):
        self.assertEqual(
            posture.replay([sample(None, 0), sample(None, 10)]),
            [{"posture": "unknown", "t_ms": 0}],
        )
        self.assertEqual(posture.replay([]), [])

    def test_hall_cutoffs_are_hard_thresholds(self):
        # ASSUMED hall thresholds can change the result even inside the jitter margin.
        cases = (
            ("hall_closed", (12, 18, 12, 18), ["closed", "unknown", "closed", "unknown"]),
            ("hall_folded", (198, 192, 198, 192), ["folded-back", "unknown", "folded-back", "unknown"]),
        )
        for hall, angles, expected in cases:
            with self.subTest(hall=hall):
                samples = [sample(angle, time, **{hall: True}) for time, angle in enumerate(angles)]
                self.assertEqual([event["posture"] for event in posture.replay(samples)], expected)

    def test_hall_thresholds_override_memory(self):
        cases = (
            (sample(12, hall_closed=True), "closed"),
            (sample(16, hall_closed=True), "unknown"),
            (sample(193, hall_folded=True), "unknown"),
            (sample(197, hall_folded=True), "folded-back"),
        )
        for previous in ("peek", "book", "flat", "tent"):
            for data, expected in cases:
                with self.subTest(previous=previous, data=data):
                    self.assertEqual(posture.classify(data, previous), expected)
        self.assertEqual(
            posture.replay([sample(90, 0), sample(14.99, 1, hall_closed=True)]),
            [{"posture": "book", "t_ms": 0}, {"posture": "closed", "t_ms": 1}],
        )

    def test_peek_reference_blocked(self):
        reference = posture.PEEK_REFERENCE
        self.assertEqual(set(reference), {"status", "reason"})
        self.assertEqual(reference["status"], "BLOCKED")
        self.assertIsInstance(reference["reason"], str)
        self.assertTrue(reference["reason"])


class TestPostureCLI(unittest.TestCase):
    def setUp(self):
        work_dir = tempfile.TemporaryDirectory(dir=os.environ.get("OPOS_HOSTFIX_TEST_TMPDIR") or None)
        self.directory = Path(self.enterContext(work_dir)).resolve()

    def write_trace(self, content, *, filename="trace.json"):
        path = self.directory / filename
        if isinstance(content, bytes):
            path.write_bytes(content)
        else:
            path.write_text(content, encoding="utf-8")
        return path

    def test_run_cli_no_path(self):
        self.assertEqual(posture.run_cli(), NO_SENSORS)

    def test_empty_trace_names(self):
        cases = (
            ('{"samples":[]}', '{"current":"unknown","name":null,"transitions":[]}\n'),
            ('{"name":null,"samples":[]}', '{"current":"unknown","name":null,"transitions":[]}\n'),
            ('{"name":"","samples":[]}', '{"current":"unknown","name":"","transitions":[]}\n'),
            ('{"name":"empty","samples":[]}', '{"current":"unknown","name":"empty","transitions":[]}\n'),
            ('{"samples":[],"Name":"x"}', '{"current":"unknown","name":null,"transitions":[]}\n'),
            ('{"samples":[],"Samples":[]}', '{"current":"unknown","name":null,"transitions":[]}\n'),
        )
        for trace, expected in cases:
            with self.subTest(trace=trace):
                self.assertEqual(posture.run_cli(self.write_trace(trace)), expected)

    def test_run_cli_canonical(self):
        path = FIXTURE_DIR / "closed-to-flat.json"
        expected = (
            '{"current":"flat","name":"closed-to-flat","transitions":'
            '[{"posture":"closed","t_ms":0},{"posture":"peek","t_ms":200},'
            '{"posture":"book","t_ms":600},{"posture":"flat","t_ms":900}]}\n'
        )
        output = posture.run_cli(path)
        self.assertEqual(output, expected)
        result = json.loads(output)
        self.assertEqual(result["current"], result["transitions"][-1]["posture"])

    def test_run_cli_golden_ascii_escapes(self):
        name = ' ~\x7f\u2028\b\f\n\r\t"\\/\x01\xff\xe9\U0001f600'
        trace = json.dumps({"name": name, "samples": []}, ensure_ascii=False)
        output = posture.run_cli(self.write_trace(trace))
        expected = (
            r'{"current":"unknown","name":" ~\u007f\u2028\b\f\n\r\t\"\\/\u0001'
            r'\u00ff\u00e9\ud83d\ude00","transitions":[]}' + "\n"
        )
        self.assertEqual(output, expected)
        self.assertTrue(output.isascii())

    def test_run_cli_escapes_all_ascii_control_characters(self):
        name = "".join(map(chr, range(0x20))) + "\x7f"
        trace = json.dumps({"name": name, "samples": []})
        expected = (
            r'{"current":"unknown","name":"\u0000\u0001\u0002\u0003\u0004\u0005\u0006\u0007'
            r"\b\t\n\u000b\f\r\u000e\u000f\u0010\u0011\u0012\u0013\u0014\u0015\u0016\u0017"
            r'\u0018\u0019\u001a\u001b\u001c\u001d\u001e\u001f\u007f","transitions":[]}' + "\n"
        )
        self.assertEqual(posture.run_cli(self.write_trace(trace)), expected)

    def test_run_cli_rejects_invalid_shapes(self):
        traces = (
            "null",
            "123",
            '"x"',
            "[]",
            '{"name":"missing samples"}',
            '{"Samples":[]}',
            '{"samples":null}',
            '{"samples":{}}',
            '{"samples":""}',
            '{"samples":[null]}',
            '{"samples":[1]}',
            '{"name":123,"samples":[]}',
            '{"name":true,"samples":[]}',
            '{"name":[],"samples":[]}',
            '{"name":{},"samples":[]}',
            '{"name":1.5,"samples":[]}',
        )
        for trace in traces:
            with self.subTest(trace=trace), self.assertRaises(ValueError):
                posture.run_cli(self.write_trace(trace))

    def test_run_cli_treats_sample_keys_as_case_sensitive(self):
        cases = (
            ("angle", "Angle", sample(5), "unknown"),
            ("hall_closed", "Hall_Closed", sample(5, hall_closed=True), "unknown"),
            ("hall_folded", "Hall_Folded", sample(200, hall_folded=True), "unknown"),
            ("sample_t_ms", "Sample_T_Ms", sample(5, sample_t_ms=-501), "peek"),
        )
        for field, spelling, data, expected in cases:
            with self.subTest(key=spelling):
                data[spelling] = data.pop(field)
                trace = json.dumps({"samples": [data]})
                self.assertEqual(
                    json.loads(posture.run_cli(self.write_trace(trace))),
                    {"current": expected, "name": None, "transitions": [{"t_ms": 0, "posture": expected}]},
                )
        with self.assertRaisesRegex(ValueError, r"\.t_ms"):
            posture.run_cli(
                self.write_trace('{"samples":[{"T_MS":0,"angle":5,"hall_closed":false,"hall_folded":false}]}')
            )

    def test_load_trace_checks_sample_objects(self):
        for root, name in (({"name": "trace"}, "trace"), ({}, None)):
            with self.subTest(root=root):
                samples = [sample()]
                path = self.write_trace(json.dumps({**root, "samples": samples}))
                self.assertEqual(posture.load_trace(path), (name, samples))
        for value in (None, 1):
            with self.subTest(value=value), self.assertRaises(ValueError):
                posture.load_trace(self.write_trace(json.dumps({"samples": [value]})))
        for trace, index in (
            ('{"samples":[{"t_ms":0},null]}', 1),
            ('{"samples":[{"t_ms":0},{"t_ms":1},[]]}', 2),
        ):
            path = self.write_trace(trace)
            for read in (posture.load_trace, posture.run_cli):
                with (
                    self.subTest(index=index, read=read.__name__),
                    self.assertRaisesRegex(ValueError, rf"samples\[{index}\]"),
                ):
                    read(path)

    def test_sample_objects_must_be_exact_dicts(self):
        class DictSubclass(dict):
            pass

        path = self.write_trace('{"samples":[]}')
        for mapping in (OrderedDict, DictSubclass):
            with self.subTest(mapping=mapping):
                data = mapping(sample())
                self.assertEqual(posture.classify(data, None), "unknown")
                with self.assertRaises(ValueError):
                    posture.replay([data])
                # The JSON decoder only produces plain dicts without a custom result.
                with (
                    patch.object(posture.json, "load", return_value={"samples": [data]}),
                    self.assertRaises(ValueError),
                ):
                    posture.load_trace(path)

    def test_run_cli_rejects_invalid_json(self):
        traces = [
            '{"samples":[',
            '{"samples":[],"samples":[]}',
            r'{"samples":[{"t_ms":0,"t\u005fms":1}]}',
            '{"samples":[],"unused":[{"nested":{"key":1,"key":2}}]}',
            '{"samples":[],"unused":[{"é":1,"é":2}]}',
            r'{"samples":[],"unused":[{"😀":1,"\ud83d\ude00":2}]}',
            b'{"name":"\xff","samples":[]}',
        ]
        for token in ("NaN", "Infinity", "-Infinity", "1e400", "-1e400"):
            traces.append('{"samples":[{"t_ms":0,"angle":' + token + "}]}")
            traces.append('{"samples":[],"unused":{"number":' + token + "}}")
        for trace in traces:
            with self.subTest(trace=trace), self.assertRaises(ValueError):
                posture.run_cli(self.write_trace(trace))

    def test_run_cli_rejects_invalid_json_grammar_and_encoding(self):
        tokens = ("01", "-01", "+1", ".5", "5.", "1e", "-", "NaN", "Infinity", "-Infinity")
        traces = (
            *('{"samples":[],"unused":' + token + "}" for token in tokens),
            '{"samples":[],}',
            '{"samples":[{},]}',
            """{"samples":[],"name":'trace'}""",
            '{"samples":[],"name":"raw\ttab"}',
            r'{"samples":[],"name":"\q"}',
            r'{"samples":[],"name":"\u12"}',
            '{"samples":[]} garbage',
            "",
            " \t\r\n",
            b'\xef\xbb\xbf{"samples":[]}',
            b'{"samples":[],"name":"\xff"}',
            '{"samples":[]}'.encode("utf-16"),
        )
        for trace in traces:
            with self.subTest(trace=trace), self.assertRaises(ValueError):
                posture.run_cli(self.write_trace(trace))

    def test_run_cli_accepts_json_numbers_and_whitespace(self):
        for angle, expected in (("0.0", "peek"), ("1E2", "book")):
            with self.subTest(angle=angle):
                trace = (
                    ' \t\r\n{ \t\r\n"samples" \t\r\n: \t\r\n'
                    f'[{{"t_ms":-0,"angle":{angle},"hall_closed":false,"hall_folded":false}}]}}\t\r\n '
                )
                result = json.loads(posture.run_cli(self.write_trace(trace)))
                self.assertEqual(
                    result, {"current": expected, "name": None, "transitions": [{"posture": expected, "t_ms": 0}]}
                )

    def test_run_cli_rounds_fraction_and_exponent_angles(self):
        cases = (
            ("360.00000000000000001", "false", "tent"),
            ("-1e-400", "false", "peek"),
            ("-5e-324", "false", "unknown"),
            ("5e-324", "false", "peek"),
            ("360.0000000000001", "false", "unknown"),
            ("14.999999999999999999", "true", "unknown"),
            ("360.000000000000028421709430404007434844970703125", "false", "tent"),
            ("360.0000000000000284217094304040074348449707031251", "false", "unknown"),
            ("14.99999999999999911182158029987476766109466552734375", "true", "unknown"),
            ("14.999999999999999111821580299874767661094665527343749999999999", "true", "closed"),
            ("-1.5", "false", "unknown"),
            ("-1e-9", "false", "unknown"),
            ("-0.0", "false", "peek"),
        )
        for angle, closed, expected in cases:
            with self.subTest(angle=angle, hall_closed=closed):
                trace = f'{{"samples":[{{"t_ms":0,"angle":{angle},"hall_closed":{closed},"hall_folded":false}}]}}'
                result = json.loads(posture.run_cli(self.write_trace(trace)))
                self.assertEqual(
                    result, {"current": expected, "name": None, "transitions": [{"posture": expected, "t_ms": 0}]}
                )

    def test_load_trace_preserves_signed_underflow(self):
        path = self.write_trace('{"samples":[{"t_ms":0,"angle":-1e-400},{"t_ms":1,"angle":1e-400}]}')
        _, samples = posture.load_trace(path)
        self.assertEqual([sample["angle"] for sample in samples], [0.0, 0.0])
        self.assertEqual([math.copysign(1.0, sample["angle"]) for sample in samples], [-1.0, 1.0])

    def test_run_cli_accepts_large_finite_floats(self):
        with self.subTest(field="unused"):
            path = self.write_trace('{"samples":[],"unused":1.7976931348623157e308}')
            self.assertEqual(posture.run_cli(path), '{"current":"unknown","name":null,"transitions":[]}\n')

        template = '{"samples":[{"t_ms":0,"hall_closed":false,"hall_folded":false,"angle":%s}]}'
        expected = '{"current":"unknown","name":null,"transitions":[{"posture":"unknown","t_ms":0}]}\n'
        for angle in ("1e100", "1.7976931348623157e308", "-1e100"):
            with self.subTest(angle=angle):
                self.assertEqual(posture.run_cli(self.write_trace(template % angle)), expected)

    def test_run_cli_rejects_unpaired_surrogate_escapes(self):
        templates = (
            '{"samples":[],"name":"%s"}',
            '{"samples":[],"unused":[{"%s":null}]}',
            '{"samples":[],"unused":[["%s"]]}',
            '{"samples":[{"t_ms":0,"unused":"%s"}]}',
            '{"samples":[{"t_ms":0,"%s":null}]}',
            '{"samples":[{"t_ms":0,"unused":["%s"]}]}',
            '{"samples":[{"t_ms":0,"unused":{"value":"%s"}}]}',
            '{"samples":[],"unused":{"nested":{"value":"%s"}}}',
        )
        for escape in (r"\ud800", r"\udfff", r"\ud800\u0041", r"\udc00\ud800"):
            for template in templates:
                with self.subTest(escape=escape, template=template), self.assertRaises(ValueError):
                    posture.run_cli(self.write_trace(template % escape))

    def test_run_cli_accepts_astral_characters(self):
        expected = r'{"current":"unknown","name":"\ud83d\ude00","transitions":[]}' + "\n"
        for name in (r"\ud83d\ude00", "😀"):
            with self.subTest(name=name):
                trace = f'{{"samples":[],"name":"{name}"}}'
                self.assertEqual(posture.run_cli(self.write_trace(trace)), expected)

    def test_run_cli_accepts_astral_keys(self):
        key = "\U0001f600".encode("utf-8")
        empty = '{"current":"unknown","name":null,"transitions":[]}\n'
        cases = (
            (b'{"samples":[],"%s":0}' % key, empty),
            (rb'{"samples":[],"a":{"\ud83d\ude00":1}}', empty),
            (
                b'{"samples":[{"t_ms":0,"%s":1}]}' % key,
                '{"current":"unknown","name":null,"transitions":[{"posture":"unknown","t_ms":0}]}\n',
            ),
        )
        for trace, expected in cases:
            with self.subTest(trace=trace):
                self.assertEqual(posture.run_cli(self.write_trace(trace)), expected)

    def test_run_cli_ignores_extra_keys(self):
        expected = '{"current":"book","name":null,"transitions":[{"posture":"book","t_ms":0}]}\n'
        for extra in ({"nested": True}, [1, False], None, "trace"):
            with self.subTest(extra=extra):
                trace = json.dumps({"samples": [sample(unused=extra)], "unused": extra})
                self.assertEqual(posture.run_cli(self.write_trace(trace)), expected)

    def test_run_cli_rejects_invalid_timestamps(self):
        missing_time = sample()
        del missing_time["t_ms"]
        for invalid in [missing_time, *(sample(t_ms=value) for value in BAD_TIMESTAMP_TYPES)]:
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, r"samples\[1\]\.t_ms"):
                trace = json.dumps({"samples": [sample(), invalid]})
                posture.run_cli(self.write_trace(trace))

    def test_run_cli_distinguishes_float_timestamp_errors(self):
        template = '{"samples":[{"angle":90,"hall_closed":false,"hall_folded":false,"t_ms":%s,"sample_t_ms":%s}]}'
        expected = {"current": "unknown", "name": None, "transitions": [{"posture": "unknown", "t_ms": 100}]}
        for token in ("0.0", "-0.0", "1.0", "1e2"):
            with self.subTest(token=token, field="t_ms"), self.assertRaisesRegex(ValueError, r"samples\[0\]\.t_ms"):
                posture.run_cli(self.write_trace(template % (token, "0")))
            with self.subTest(token=token, field="sample_t_ms"):
                output = posture.run_cli(self.write_trace(template % ("100", token)))
                self.assertEqual(json.loads(output), expected)

    def test_run_cli_preserves_valid_timestamps_and_sample_errors(self):
        trace = json.dumps(
            {
                "unused_min": I64_MIN,
                "unused_max": I64_MAX,
                "samples": [
                    sample(t_ms=I64_MIN, sample_t_ms=I64_MIN),
                    sample(220, t_ms=I64_MAX, sample_t_ms=I64_MAX),
                    sample(t_ms=9, sample_t_ms=None),
                ],
            }
        )
        output = posture.run_cli(self.write_trace(trace))
        self.assertEqual(
            output,
            '{"current":"unknown","name":null,"transitions":[{"posture":"book","t_ms":-9223372036854775808},'
            '{"posture":"tent","t_ms":9223372036854775807},{"posture":"unknown","t_ms":9}]}\n',
        )

    def test_run_cli_rejects_out_of_range_integers(self):
        for number in (I64_MIN - 1, I64_MAX + 1):
            traces = {
                "unused": {"samples": [], "unused": number},
                "array element": {"samples": [], "unused": [number]},
                **{field: {"samples": [sample(**{field: number})]} for field in ("sample_t_ms", "angle", "t_ms")},
            }
            for location, trace in traces.items():
                with self.subTest(number=number, location=location), self.assertRaises(ValueError):
                    posture.run_cli(self.write_trace(json.dumps(trace)))

    def test_run_cli_rejects_very_large_json_integers(self):
        huge = "1" + "0" * 4999
        for token in (huge, "-" + huge):
            for template in ('{"samples":[],"unused":%s}', '{"samples":[{"t_ms":0,"angle":%s}]}'):
                with (
                    self.subTest(negative=token.startswith("-"), template=template),
                    self.assertRaisesRegex(ValueError, "JSON integer must be a signed 64-bit integer"),
                ):
                    posture.run_cli(self.write_trace(template % token))

    def test_main_success(self):
        for args, expected in (
            (["posture"], NO_SENSORS),
            (
                ["posture", str(self.write_trace('{"samples":[]}'))],
                '{"current":"unknown","name":null,"transitions":[]}\n',
            ),
        ):
            with self.subTest(args=args):
                write = Mock()
                self.call_main(args, write)
                write.assert_called_once_with(1, expected.encode("ascii"))

    def call_main(self, args, write):
        class UntouchableStream:
            def __getattribute__(self, name):
                raise AssertionError(f"main tried to use a standard stream: {name}")

        with (
            patch.object(sys, "argv", ["hostfix", *args]),
            patch.object(sys, "stdout", UntouchableStream()),
            patch.object(sys, "stderr", UntouchableStream()),
            patch.object(cli, "_write_all", write),
        ):
            cli.main()

    def assert_main_failure(self, args):
        write = Mock()
        with self.assertRaises(SystemExit) as error:
            self.call_main(args, write)
        self.assertEqual(error.exception.code, 2)
        self.assertEqual(write.call_count, 1)
        fd, message = write.call_args.args
        self.assertEqual(fd, 2)
        self.assert_one_stderr_line(message)

    def assert_one_stderr_line(self, message):
        self.assertTrue(message.isascii())
        self.assertTrue(message.endswith(b"\n"))
        self.assertNotRegex(message[:-1], rb"[\n\r\v\f\x1c-\x1e]")

    def test_stderr_line_check_rejects_crlf(self):
        with self.assertRaises(AssertionError):
            self.assert_one_stderr_line(b"x\r\n")

    def test_write_all_retries_short_writes(self):
        received = bytearray()

        def short_write(fd, data):
            self.assertEqual(fd, 1)
            received.extend(data[:3])
            return min(3, len(data))

        with patch.object(cli.os, "write", side_effect=short_write):
            cli._write_all(1, b"abcdefgh")
        self.assertEqual(received, b"abcdefgh")

    def test_fail_retries_short_stderr_writes(self):
        received = bytearray()
        descriptors = []

        def short_write(fd, data):
            descriptors.append(fd)
            received.extend(data[:3])
            return min(3, len(data))

        with patch.object(cli.os, "write", side_effect=short_write), self.assertRaises(SystemExit) as error:
            cli._fail("abcdefgh ijklmnop")
        self.assertEqual(error.exception.code, 2)
        self.assertEqual(set(descriptors), {2})
        self.assertEqual(received, b"abcdefgh ijklmnop\n")

    def test_fail_preserves_partial_stderr_on_write_failure(self):
        for outcome in (BlockingIOError("would block"), OSError("write failed"), 0):
            with self.subTest(outcome=outcome):
                received = bytearray()

                def write_partial(_fd, data, outcome=outcome, received=received):
                    if not received:
                        received.extend(data[:3])
                        return 3
                    if isinstance(outcome, OSError):
                        raise outcome
                    return outcome

                with (
                    patch.object(cli.os, "write", side_effect=write_partial) as write,
                    self.assertRaises(SystemExit) as error,
                ):
                    cli._fail("abcdefgh ijklmnop")
                self.assertEqual(error.exception.code, 2)
                self.assertEqual(received, b"abc")
                self.assertEqual([entry.args[0] for entry in write.call_args_list], [2, 2])

    def test_main_preserves_partial_stdout_on_write_failure(self):
        received = {1: bytearray(), 2: bytearray()}

        def write_partial(fd, data):
            if fd == 1:
                if received[1]:
                    raise OSError("write failed")
                data = data[:3]
            received[fd].extend(data)
            return len(data)

        with (
            patch.object(sys, "argv", ["x", "posture"]),
            patch.object(cli.os, "write", side_effect=write_partial) as write,
            self.assertRaises(SystemExit) as error,
        ):
            cli.main()
        self.assertEqual(error.exception.code, 2)
        self.assertEqual(received[1], b'{"c')
        self.assert_one_stderr_line(received[2])
        self.assertEqual([entry.args[0] for entry in write.call_args_list], [1, 1, 2])

    def test_write_all_raises_on_error_or_zero(self):
        error = OSError("descriptor unavailable")
        with patch.object(cli.os, "write", side_effect=error), self.assertRaises(OSError) as raised:
            cli._write_all(1, b"x")
        self.assertIs(raised.exception, error)
        with patch.object(cli.os, "write", side_effect=[0]) as write, self.assertRaises(OSError):
            cli._write_all(1, b"x")
        write.assert_called_once()

    def test_main_handles_descriptor_write_errors(self):
        for stderr_error in (None, OSError("stderr unavailable")):
            with self.subTest(stderr_error=stderr_error):
                write = Mock(side_effect=[OSError("stdout unavailable"), stderr_error])
                with self.assertRaises(SystemExit) as error:
                    self.call_main(["posture"], write)
                self.assertEqual(error.exception.code, 2)
                message = write.call_args.args[1]
                self.assertEqual(write.call_args_list, [call(1, NO_SENSORS.encode("ascii")), call(2, message)])
                self.assertIn(b"Error writing stdout", message)
                self.assert_one_stderr_line(message)

    def test_main_failures(self):
        bad_trace = self.write_trace('{"samples":[{"t_ms":null}]}')
        invalid_utf8 = self.directory / "invalid.json"
        invalid_utf8.write_bytes(b"\xff")
        for args in (
            [],
            ["unrecognized\ncommand"],
            [".hostfix_oracle.posture"],
            ["posture", ""],
            ["posture", str(self.directory)],
            ["posture", str(self.directory / "absent.json")],
            ["posture", str(bad_trace)],
            ["posture", str(invalid_utf8)],
            ["posture", str(bad_trace), "extra"],
            ["layout"],
            ["inventory"],
        ):
            with self.subTest(args=args):
                self.assert_main_failure(args)

    def test_main_rejects_extra_argument_after_valid_path(self):
        self.assert_main_failure(["posture", str(FIXTURE_DIR / "closed-to-flat.json"), "extra"])

    def test_main_unknown_commands_with_line_separators(self):
        for separator in ("\r", "\v", "\f", "\x1c", "\x1d", "\x1e", "\x85", "\u2028", "\u2029"):
            with self.subTest(separator=separator):
                self.assert_main_failure([f"unrecognized{separator}command"])

    def run_module(self, *args, cwd=REPO_ROOT, env=None, close_fds=(), resource_limit=None, unbuffered=False, **kwargs):
        command = [sys.executable, "-B"]
        if unbuffered:
            command.append("-u")
        command.extend(("-m", "tests.hostfix_oracle", *args))
        setup = []
        if close_fds:
            setup.append(f"for fd in {close_fds!r}: os.close(fd)")
        if resource_limit is not None:
            kind, limits = resource_limit
            setup.extend(("import resource", f"resource.setrlimit({kind}, {limits!r})"))
        if setup:
            bootstrap = "\n".join(("import os, sys", *setup, "os.execv(sys.argv[1], sys.argv[1:])"))
            command = [sys.executable, "-B", "-c", bootstrap, *command]
        run_env = {**os.environ, **(env or {}), "PYTHONPATH": str(REPO_ROOT)}
        run_env.pop("PYTHONSAFEPATH", None)
        # These settings put the interpreter outside an ordinary run in C11.
        for variable in ("PYTHONINSPECT", "PYTHONVERBOSE", "PYTHONPROFILEIMPORTTIME"):
            run_env.pop(variable, None)
        # A locale warning can add a line to stderr before main() starts.
        if run_env.get("PYTHONCOERCECLOCALE") == "warn":
            run_env.pop("PYTHONCOERCECLOCALE")
        options = {"stdout": subprocess.PIPE, "stderr": subprocess.PIPE, **kwargs}
        return subprocess.run(command, cwd=cwd, env=run_env, check=False, timeout=60, **options)

    def test_module_discards_interpreter_diagnostic_settings(self):
        for settings in (
            {"PYTHONINSPECT": "1", "PYTHONVERBOSE": "1", "PYTHONPROFILEIMPORTTIME": "1"},
            {"PYTHONCOERCECLOCALE": "warn", "LC_ALL": "C"},
        ):
            with self.subTest(settings=settings), patch.dict(os.environ, settings):
                result = self.run_module("bogus")
                self.assertEqual(result.returncode, 2)
                self.assert_one_stderr_line(result.stderr)

    @unittest.skipUnless(os.name == "posix", "requires a POSIX C locale")
    def test_module_posture_reads_utf8_in_c_locale(self):
        path = self.write_trace(b'{"name":"\xf0\x9f\x98\x80","samples":[]}')
        result = self.run_module(
            "posture", str(path), env={"LC_ALL": "C", "PYTHONCOERCECLOCALE": "0", "PYTHONUTF8": "0"}
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(result.stdout, rb'{"current":"unknown","name":"\ud83d\ude00","transitions":[]}' b"\n")

    def test_module_posture_ignores_stdout_encoding(self):
        path = FIXTURE_DIR / "closed-to-flat.json"
        result = self.run_module("posture", str(path), env={"PYTHONIOENCODING": "utf-16"})
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(result.stdout, posture.run_cli(path).encode("ascii"))
        self.assertTrue(result.stdout.isascii())
        self.assertNotIn(b"\0", result.stdout)

    @unittest.skipUnless(os.name == "posix", "requires POSIX pipe behavior")
    def test_module_posture_handles_broken_pipe(self):
        read_end, write_end = os.pipe()
        os.close(read_end)
        try:
            result = self.run_module("posture", str(FIXTURE_DIR / "closed-to-flat.json"), stdout=write_end)
        finally:
            os.close(write_end)
        self.assertEqual(result.returncode, 2)
        self.assert_one_stderr_line(result.stderr)
        self.assertNotIn(b"Exception ignored", result.stderr)

    @unittest.skipUnless(os.name == "posix", "requires a POSIX file size limit")
    def test_module_posture_handles_file_size_limit(self):
        import resource

        path = self.directory / "stdout"
        with path.open("wb") as output:
            result = self.run_module("posture", stdout=output, resource_limit=(resource.RLIMIT_FSIZE, (10, 10)))
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(path.read_bytes(), b'{"current"')
        self.assert_one_stderr_line(result.stderr)
        self.assertIn(b"Error writing stdout", result.stderr)

    @unittest.skipUnless(os.name == "posix", "requires POSIX descriptor inheritance")
    def test_module_handles_closed_descriptors(self):
        fixture = str(FIXTURE_DIR / "closed-to-flat.json")
        cases = (((1,), ("posture", fixture)), ((2,), ("bogus",)), ((1, 2), ("posture", fixture)))
        for descriptors, args in cases:
            with self.subTest(descriptors=descriptors):
                result = self.run_module(*args, close_fds=descriptors)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(result.stdout, b"")
                if 2 in descriptors:
                    self.assertEqual(result.stderr, b"")
                else:
                    self.assert_one_stderr_line(result.stderr)
                    self.assertNotIn(b"Traceback", result.stderr)

    @unittest.skipUnless(os.name == "posix", "requires POSIX pipe behavior")
    def test_module_handles_broken_stderr_pipe(self):
        read_end, write_end = os.pipe()
        os.close(read_end)
        try:
            result = self.run_module("bogus", stderr=write_end)
        finally:
            os.close(write_end)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")

    @unittest.skipUnless(os.name == "posix", "requires a POSIX non-blocking pipe")
    def test_module_handles_full_stdout_pipe(self):
        for unbuffered in (False, True):
            with self.subTest(unbuffered=unbuffered):
                read_end, write_end = os.pipe()
                with os.fdopen(read_end, "rb") as contents:
                    try:
                        os.set_blocking(write_end, False)
                        filled = 0
                        for chunk in (b"x" * 4096, b"x"):
                            with self.assertRaises(BlockingIOError):
                                while True:
                                    filled += os.write(write_end, chunk)
                        result = self.run_module("posture", stdout=write_end, unbuffered=unbuffered)
                    finally:
                        os.close(write_end)
                    self.assertEqual(contents.read(), b"x" * filled)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assert_one_stderr_line(result.stderr)

    def test_module_ignores_stderr_encoding(self):
        for encoding in ("unicode_escape", "utf-16"):
            with self.subTest(encoding=encoding):
                result = self.run_module("bogus", env={"PYTHONIOENCODING": encoding})
                self.assertEqual(result.returncode, 2)
                self.assert_one_stderr_line(result.stderr)
                self.assertIn(b"bogus", result.stderr)

    def test_module_escapes_non_ascii_in_stderr(self):
        cases = [("é", rb"\xe9")]
        if os.name == "posix":
            command = os.fsdecode(b"\xff")
            cases.append((command, command.encode("ascii", "backslashreplace")))
        for command, escape in cases:
            with self.subTest(command=command):
                result = self.run_module(command)
                self.assertEqual(result.returncode, 2)
                self.assert_one_stderr_line(result.stderr)
                self.assertIn(escape, result.stderr)

    def test_module_posture_no_path(self):
        result = self.run_module("posture")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout, NO_SENSORS.encode("ascii"))
        self.assertEqual(result.stderr, b"")

    def test_module_dash_is_a_file_path(self):
        for name in ("-", "--", "-x"):
            relative_directory = Path(f"case-{name}")
            cwd = self.directory / relative_directory
            cwd.mkdir()
            with self.subTest(name=name, file_exists=False):
                result = self.run_module("posture", name, cwd=cwd, input=b'{"samples":[]}\n')
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assert_one_stderr_line(result.stderr)

            with self.subTest(name=name, file_exists=True):
                self.write_trace('{"name":"dash","samples":[]}', filename=relative_directory / name)
                result = self.run_module("posture", name, cwd=cwd, input=b'{"name":"other","samples":[]}\n')
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stderr, b"")
                self.assertEqual(result.stdout, b'{"current":"unknown","name":"dash","transitions":[]}\n')

    def test_main_internal_error(self):
        with patch.object(posture, "run_cli", side_effect=RuntimeError("first line\nsecond line")):
            self.assert_main_failure(["posture"])

    def test_main_rejects_excessive_nesting(self):
        # This depth exercises Python's recursion limit and sets no threshold for ports.
        trace = '{"samples":[],"unused":' + "[" * 100_000 + "0" + "]" * 100_000 + "}"
        self.assert_main_failure(["posture", str(self.write_trace(trace))])


if __name__ == "__main__":
    unittest.main()
