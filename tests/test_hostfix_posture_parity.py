# SPDX-License-Identifier: GPL-3.0-or-later
"""Byte-for-byte parity between the host-only Rust CLI and the Python oracle."""

import errno
import json
import os
import random
import subprocess
import sys
import tempfile
import unittest
from itertools import count, product
from pathlib import Path
from unittest.mock import patch

from tests.hostfix_oracle import __main__ as oracle_cli

REPO_ROOT = Path(__file__).resolve().parents[1]
FIXTURES = REPO_ROOT / "tests" / "fixtures" / "hostfix" / "posture"
I64_MIN = -(2**63)
I64_MAX = 2**63 - 1
TRACE_COUNT = 2_400
SEED = 0x504F5354

ANGLE_TOKENS = (
    "-1e-400",
    "-5e-324",
    "5e-324",
    "-0",
    "0",
    "5",
    "9.999",
    "10",
    "14.999999999999999999",
    "15",
    "55",
    "59.999",
    "60",
    "64.999",
    "65",
    "169.999",
    "170",
    "174.999",
    "175",
    "179.999",
    "180",
    "194.999",
    "195",
    "199.999",
    "200",
    "204.999",
    "205",
    "360.00000000000000001",
    "360.000000000000028421709430404007434844970703125",
    "360.0000000000000284217094304040074348449707031251",
    "360.0000000000001",
    "361",
    "1.7976931348623157e308",
    r'"\u0031"',
    "false",
    "null",
    "[]",
    "{}",
)
INVALID_TOKENS = (
    b"NaN",
    b"Infinity",
    b"-Infinity",
    b"1e400",
    b"-1e400",
    b"01",
    b"+1",
    b"1.",
    b"1e",
    b"-",
    b"9223372036854775808",
    b"-9223372036854775809",
    rb'"\ud800"',
    rb'"\udc00"',
    rb'"\u123' + "é".encode() + b'"',
    b'"\xff"',
    b'"\x00"',
    b'"\t"',
)


def generated_sample(rng):
    time = rng.choice((I64_MIN, I64_MAX, rng.randint(-1500, 1500)))
    sample = {"t_ms": time}
    if rng.randrange(5):
        sample["angle"] = rng.choice(ANGLE_TOKENS)
    if rng.randrange(6):
        sample["hall_closed"] = rng.choice(("false", "false", "false", "true", "null", "0"))
    if rng.randrange(6):
        sample["hall_folded"] = rng.choice(("false", "false", "false", "true", "null", '"false"'))
    if rng.randrange(3):
        sample["sample_t_ms"] = rng.choice(
            (time, max(I64_MIN, time - 500), max(I64_MIN, time - 501), I64_MIN, I64_MAX, "null", "false", "1e3", "1.0")
        )
    return "{" + ",".join(f'"{key}":{value}' for key, value in sample.items()) + "}"


def generated_traces(count, seed):
    rng = random.Random(seed)
    for index in range(count):
        samples = ",".join(generated_sample(rng) for _ in range(rng.randrange(1, 14)))
        name = json.dumps(rng.choice((None, "", "a/é😀\x7f", "first\r\nsecond", '"\\')), ensure_ascii=False)
        trace = f'{{"name":{name},"samples":[{samples}],"ignored":[1,{{"extra":[-0,true,null]}}]}}'.encode()
        mode = index % 12
        if mode == 6:
            pos = rng.randrange(len(trace))
            trace = trace[:pos] + bytes((rng.randrange(256),)) + trace[pos + 1 :]
        elif mode == 7:
            trace = trace[: rng.randrange(len(trace))]
        elif mode == 8:
            trace = trace[:-1] + b',"extra":[{"nested":' + rng.choice(INVALID_TOKENS) + b"}]}"
        elif mode == 9:
            trace = trace[:-1] + rb',"extra":[{"a":1,"\u0061":2}]}'
        elif mode == 10:
            token = rng.choice((b"1.0", b"1e3", b"true", b"null", b'"1"', b"[]"))
            trace = b'{"samples":[' + samples.encode() + b',{"t_ms":' + token + b"}]}"
        elif mode == 11:
            trace = rng.choice(
                (b"\xef\xbb\xbf" + trace, trace + b"{}", b'{"samples":null}', b'{"samples":[null]}', b"[]")
            )
        yield trace


def oracle_result(path):
    # Reuse the real CLI entry point for bulk cases. Starting a fresh Python
    # interpreter for each trace would dominate the runtime.
    written = {1: bytearray(), 2: bytearray()}

    def capture(fd, data):
        written[fd].extend(data)

    args = ["hostfix", "posture", str(path)]
    with patch.object(sys, "argv", args), patch.object(oracle_cli, "_write_all", capture):
        try:
            oracle_cli.main()
        except SystemExit as exc:
            status = exc.code
        else:
            status = 0
    return subprocess.CompletedProcess(args, status, bytes(written[1]), bytes(written[2]))


@unittest.skipUnless("OPOS_HOSTFIX_BIN" in os.environ, "OPOS_HOSTFIX_BIN is unset")
class TestPostureParity(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.binary = Path(os.environ["OPOS_HOSTFIX_BIN"]).resolve()
        if not cls.binary.is_file() or not os.access(cls.binary, os.X_OK):
            raise RuntimeError(f"OPOS_HOSTFIX_BIN is not runnable: {cls.binary}")

    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=os.environ.get("OPOS_HOSTFIX_TEST_TMPDIR") or None)
        self.directory = Path(self.enterContext(temp)).resolve()

    def assert_diagnostic(self, stderr):
        self.assertTrue(stderr.isascii(), stderr)
        self.assertTrue(stderr.endswith(b"\n"), stderr)
        self.assertNotRegex(stderr[:-1], rb"[\n\r\v\f\x1c-\x1e]")

    def assert_parity(self, oracle, binary, *, stderr_available=True):
        self.assertIn(oracle.returncode, (0, 2), oracle.stderr)
        self.assertEqual(binary.returncode, oracle.returncode, (binary.stderr, oracle.stderr))
        self.assertEqual(binary.stdout, oracle.stdout)
        if oracle.returncode == 2 and stderr_available:
            self.assert_diagnostic(oracle.stderr)
            self.assert_diagnostic(binary.stderr)
        elif stderr_available:
            self.assertEqual(binary.stderr, b"")
            self.assertEqual(oracle.stderr, b"")
        else:
            self.assertIn(binary.stderr, (None, b""))
            self.assertIn(oracle.stderr, (None, b""))

    def call_both(self, *args, cwd=REPO_ROOT, env=None, setup="", unbuffered=False, outputs=None, **kwargs):
        run_env = {key: value for key, value in os.environ.items() if not key.startswith("PYTHON")}
        run_env.update(PYTHONPATH=str(REPO_ROOT), PYTHONWARNINGS="error")
        run_env.update(env or {})
        oracle = [sys.executable, "-B"]
        if unbuffered:
            oracle.append("-u")
        oracle.extend(("-m", "tests.hostfix_oracle"))
        bootstrap = []
        if setup:
            bootstrap = [sys.executable, "-B", "-c", f"import os, sys\n{setup}\nos.execv(sys.argv[1], sys.argv[1:])"]
        if outputs is None:
            outputs = (subprocess.PIPE, subprocess.PIPE)
        return [
            subprocess.run(
                [*bootstrap, *command, *args],
                cwd=cwd,
                env=run_env,
                check=False,
                timeout=10,
                **{"stdout": stdout, "stderr": subprocess.PIPE, **kwargs},
            )
            for command, stdout in zip((oracle, [self.binary]), outputs, strict=True)
        ]

    def compare_trace(self, path):
        oracle = oracle_result(path)
        binary = subprocess.run(
            [self.binary, "posture", path], cwd=REPO_ROOT, capture_output=True, check=False, timeout=10
        )
        self.assert_parity(oracle, binary)

    def test_fixtures(self):
        paths = sorted(path for path in FIXTURES.rglob("*") if path.is_file())
        self.assertTrue(paths)
        for path in paths:
            with self.subTest(path=path.relative_to(FIXTURES)):
                self.assert_parity(*self.call_both("posture", path))

    def test_cli_arguments_and_environment(self):
        fixture = FIXTURES / "closed-to-flat.json"
        for args, status in (
            (("posture",), 0),
            (("posture", fixture), 0),
            ((), 2),
            (("layout",), 2),
            (("inventory",), 2),
            (("unrecognized\r\v\f\x1c\x85\u2028\u2029é",), 2),
            (("posture", ""), 2),
            (("posture", self.directory), 2),
            (("posture", self.directory / "missing.json"), 2),
            (("posture", fixture, "extra"), 2),
        ):
            with self.subTest(args=args):
                oracle, binary = self.call_both(*args)
                self.assertEqual(oracle.returncode, status)
                self.assert_parity(oracle, binary)

        for env in (
            {"PYTHONIOENCODING": "utf-16"},
            {"LC_ALL": "C", "PYTHONCOERCECLOCALE": "0", "PYTHONUTF8": "0"},
        ):
            with self.subTest(env=env):
                path = self.directory / "unicode.json"
                path.write_bytes('{"name":"é😀","samples":[]}'.encode())
                self.assert_parity(*self.call_both("posture", path, env=env, unbuffered=True))
                self.assert_parity(*self.call_both("bogus", env=env))

    def test_dash_paths(self):
        for name in ("-", "--", "-x"):
            with self.subTest(name=name):
                kwargs = {"cwd": self.directory, "input": b'{"name":"stdin","samples":[]}'}
                oracle, binary = self.call_both("posture", name, **kwargs)
                self.assertEqual(oracle.returncode, 2)
                self.assert_parity(oracle, binary)
                (self.directory / name).write_bytes(b'{"name":"file","samples":[]}')
                oracle, binary = self.call_both("posture", name, **kwargs)
                self.assertEqual(oracle.returncode, 0)
                self.assert_parity(oracle, binary)

    @unittest.skipUnless(os.name == "posix", "requires POSIX path bytes")
    def test_raw_path_bytes(self):
        name = b"trace-\xff.json"
        self.assert_parity(*self.call_both(b"\xff"))
        self.assert_parity(*self.call_both("posture", name, cwd=self.directory))

    @unittest.skipUnless(os.name == "posix", "requires POSIX path bytes")
    def test_existing_raw_path_bytes(self):
        name = b"trace-\xff.json"
        path = os.fsencode(self.directory) + b"/" + name
        try:
            output = open(path, "wb")
        except OSError as exc:
            if exc.errno not in (errno.EINVAL, errno.EILSEQ, errno.EPERM):
                raise
            self.skipTest(f"cannot create a non-UTF-8 file name: {exc}")
        with output:
            output.write(b'{"name":"raw path","samples":[]}')
        oracle, binary = self.call_both("posture", name, cwd=self.directory)
        self.assertEqual(oracle.returncode, 0, oracle.stderr)
        self.assert_parity(oracle, binary)

    @unittest.skipUnless(os.name == "posix", "requires POSIX descriptor inheritance")
    def test_closed_descriptors(self):
        fixture = FIXTURES / "closed-to-flat.json"
        cases = (
            ((0,), ("posture", fixture), 0),
            ((1,), ("posture",), 2),
            ((1,), ("posture", fixture), 2),
            ((2,), ("bogus",), 2),
            ((2,), ("posture", fixture), 0),
            ((1, 2), ("posture", fixture), 2),
        )
        for fds, args, status in cases:
            with self.subTest(fds=fds, args=args):
                setup = f"for fd in {fds!r}: os.close(fd)"
                oracle, binary = self.call_both(*args, setup=setup)
                self.assertEqual(oracle.returncode, status)
                self.assert_parity(oracle, binary, stderr_available=2 not in fds)

    @unittest.skipUnless(os.name == "posix", "requires POSIX descriptor inheritance")
    def test_read_only_stdout(self):
        with (FIXTURES / "closed-to-flat.json").open("rb") as fixture:
            oracle, binary = self.call_both("posture", stdout=fixture, stderr=subprocess.PIPE)
        self.assertEqual(oracle.returncode, 2)
        self.assert_parity(oracle, binary)

    @unittest.skipUnless(os.name == "posix", "requires POSIX pipes")
    def test_broken_pipes(self):
        for stream, args in (("stdout", ("posture",)), ("stderr", ("bogus",))):
            with self.subTest(stream=stream):
                reader, writer = os.pipe()
                os.close(reader)
                options = {"stdout": subprocess.PIPE, "stderr": subprocess.PIPE, stream: writer}
                try:
                    oracle, binary = self.call_both(*args, **options)
                finally:
                    os.close(writer)
                self.assertEqual(oracle.returncode, 2)
                self.assert_parity(oracle, binary, stderr_available=stream != "stderr")

    @unittest.skipUnless(os.name == "posix", "requires POSIX resource limits")
    def test_file_size_limit(self):
        oracle_output = self.directory / "oracle-stdout"
        binary_output = self.directory / "binary-stdout"
        setup = (
            "import resource, signal\n"
            "try:\n"
            "    resource.setrlimit(resource.RLIMIT_FSIZE, (10, 10))\n"
            "except (AttributeError, OSError, ValueError):\n"
            "    os._exit(77)\n"
            "signal.signal(signal.SIGXFSZ, signal.SIG_DFL)"
        )
        with oracle_output.open("wb") as oracle_file, binary_output.open("wb") as binary_file:
            oracle, binary = self.call_both("posture", setup=setup, outputs=(oracle_file, binary_file))
        if oracle.returncode == binary.returncode == 77:
            self.skipTest("cannot lower RLIMIT_FSIZE in a child")
        self.assertEqual(oracle.returncode, 2, oracle.stderr)
        self.assertEqual(oracle_output.read_bytes(), b'{"current"')
        self.assertEqual(binary_output.read_bytes(), oracle_output.read_bytes())
        self.assert_parity(oracle, binary)

    def test_targeted_traces(self):
        sample = b'{"t_ms":%s,"sample_t_ms":%s,"angle":%s,"hall_closed":%s,"hall_folded":false}'
        invalid_nested = tuple(b'{"samples":[],"ignored":[{"x":' + token + b"}]}" for token in INVALID_TOKENS)
        cases = {
            "ascii-output": rb'{"name":"\"\\\/\b\f\n\r\t\u0000\u001f\u007f\u00e9\ud83d\ude00","samples":[]}',
            "raw-astral": '{"name":"😀","samples":[]}'.encode(),
            "negative-zero": b'{"samples":[{"t_ms":-0,"angle":-0,"hall_closed":false,"hall_folded":false}]}',
            "null-time-and-age-extremes": b'{"samples":['
            + b",".join(
                sample % args
                for args in (
                    (b"0", b"null", b"90", b"false"),
                    (b"1", b"1", b"90", b"false"),
                    (b"9223372036854775807", b"-9223372036854775808", b"90", b"false"),
                    (b"-9223372036854775808", b"9223372036854775807", b"220", b"false"),
                    (b"510", b"10", b"90", b"false"),
                    (b"511", b"10", b"90", b"false"),
                    (b"9", b"10", b"90", b"false"),
                )
            )
            + b"]}",
            "decoded-duplicate": rb'{"samples":[{"t_ms":0,"t\u005fms":1}]}',
            "astral-duplicate": r'{"samples":[],"ignored":{"😀":0,"\ud83d\ude00":1}}'.encode(),
            "bom": b'\xef\xbb\xbf{"samples":[]}',
            "trailing-data": b'{"samples":[]}{}',
            "trailing-comma": b'{"samples":[],}',
            "deep": b'{"samples":[],"ignored":' + b"[" * 100_000 + b"0" + b"]" * 100_000 + b"}",
        }
        for token in (b"1.0", b"1e3"):
            cases[f"timestamp-{token!r}"] = b'{"samples":[' + sample % (token, b"0", b"1", b"false") + b"]}"
        for token in ANGLE_TOKENS:
            for hall in (b"true", b"false"):
                cases[f"angle-{token}-{hall!r}"] = b'{"samples":[' + sample % (b"0", b"0", token.encode(), hall) + b"]}"
        cases.update({f"invalid-nested-{index}": trace for index, trace in enumerate(invalid_nested)})
        path = self.directory / "targeted.json"
        for name, trace in cases.items():
            with self.subTest(name=name):
                path.write_bytes(trace)
                self.compare_trace(path)

    def test_posture_boundaries(self):
        seeds = (("no-memory", None), ("peek", 30), ("book", 90), ("flat", 185), ("tent", 220))
        halls = ((False, False), (True, False), (False, True), (True, True))
        thresholds = (0, 15, 55, 60, 65, 170, 175, 180, 195, 200, 205, 360)
        angles = tuple(edge + offset for edge in thresholds for offset in (-1, -0.5, 0, 0.0, 0.5, 1))
        ages = (499, 500, 501, -1)
        timestamps = count()

        path = self.directory / "posture-boundaries.json"
        for (memory, seed), (hall_closed, hall_folded) in product(seeds, halls):
            with self.subTest(memory=memory, hall_closed=hall_closed, hall_folded=hall_folded):
                samples = []
                for angle, age in product(angles, ages):
                    # Reset before each probe so it starts from the chosen posture.
                    samples.append({"t_ms": next(timestamps)})
                    if seed is not None:
                        samples.append(
                            {"t_ms": next(timestamps), "angle": seed, "hall_closed": False, "hall_folded": False}
                        )
                    t_ms = next(timestamps)
                    samples.append(
                        {
                            "t_ms": t_ms,
                            "angle": angle,
                            "hall_closed": hall_closed,
                            "hall_folded": hall_folded,
                            "sample_t_ms": t_ms - age,
                        }
                    )
                path.write_bytes(json.dumps({"samples": samples}).encode())
                self.compare_trace(path)

    def test_seeded_traces(self):
        path = self.directory / "seeded.json"
        for index, trace in enumerate(generated_traces(TRACE_COUNT, SEED)):
            with self.subTest(index=index, seed=SEED):
                path.write_bytes(trace)
                self.compare_trace(path)
