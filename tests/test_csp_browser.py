# SPDX-License-Identifier: GPL-3.0-or-later
"""One real Chromium load with the HTTP Content Security Policy enforced."""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from tests import test_uxr_acceptance as browser
from tests import webclient


class TestCspBrowser(unittest.TestCase):
    def test_main_page_load_has_no_csp_violations(self):
        chrome = browser.find_chrome()
        node = shutil.which("node")
        if not chrome or not node:
            self.skipTest("requires headless Chromium and Node.js")
        with tempfile.TemporaryDirectory(prefix="opos-csp-") as tmp:
            try:
                proc, debug_port = browser._launch(chrome, tmp)
            except (OSError, RuntimeError) as error:
                self.skipTest("Chromium unavailable: " + str(error))
            self.addCleanup(browser._kill, proc)
            with webclient.Running() as server:
                result = subprocess.run(
                    [
                        node,
                        str(Path(__file__).with_name("csp_smoke_driver.mjs")),
                        str(debug_port),
                        f"http://127.0.0.1:{server.port}/?demo=1",
                    ],
                    check=False,
                    capture_output=True,
                    text=True,
                    timeout=35,
                    env=os.environ.copy(),
                )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("zero violations", result.stdout)
