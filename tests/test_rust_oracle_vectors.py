# SPDX-License-Identifier: GPL-3.0-or-later
"""Keep the Rust vectors tied to the Python brightness and battery oracles."""

import importlib.util
import unittest
from pathlib import Path


class RustOracleTests(unittest.TestCase):
    def test_vectors_match_python(self):
        oracle = Path(__file__).resolve().parents[1] / "rust" / "oracle"
        for name in ("brightness", "battery"):
            with self.subTest(oracle=name):
                spec = importlib.util.spec_from_file_location(f"{name}_oracle", oracle / f"gen_{name}.py")
                module = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(module)
                self.assertEqual((oracle / f"{name}.tsv").read_text(encoding="utf-8"), module.vectors())
