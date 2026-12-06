# SPDX-License-Identifier: GPL-3.0-or-later
import importlib.util
import os
import tempfile
import unittest
from pathlib import Path

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
spec = importlib.util.spec_from_file_location("check", os.path.join(ROOT, "guard", "check.py"))
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

ARCHIVES = (
    "payload.tar",
    "payload.tar.gz",
    "payload.tar.xz",
    "payload.tar.zst",
    "PAYLOAD.TAR.GZ",
    "dir/sub/rootfs.tar",
)
TARGETS = (
    "opos.target",
    "graphical.target",
    "multi-user.target",
    "network-pre.target",
    "packaging/opos-os/overlay/usr/lib/systemd/system/opos.target",
)


class TestGuardBlobPatterns(unittest.TestCase):
    def test_staged(self):
        for name in ARCHIVES:
            with self.subTest(name=name):
                self.assert_blob_error(check.blob_errors([name], staged=True, blobs={name: b"x"}))
        for name in TARGETS:
            with self.subTest(name=name):
                self.assertEqual(check.blob_errors([name], staged=True, blobs={name: b"x"}), [])

    def test_unstaged(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in ARCHIVES:
                with self.subTest(name=name):
                    path = Path(directory) / os.path.basename(name)
                    path.write_bytes(b"")
                    self.assert_blob_error(check.blob_errors([str(path)]))
            for name in TARGETS:
                with self.subTest(name=name):
                    path = Path(directory) / os.path.basename(name)
                    path.write_bytes(b"")
                    self.assertEqual(check.blob_errors([str(path)]), [])

    def assert_blob_error(self, errors):
        self.assertEqual(len(errors), 1, errors)
        self.assertTrue(errors[0].endswith(": device image or vendor blob"), errors[0])
