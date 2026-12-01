# SPDX-License-Identifier: GPL-3.0-or-later
"""Radio watch lines and the restart actions. Fakes only."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from opos.net import Net, Run
from opos.radio_watch import watch


class Watch(unittest.TestCase):
    def test_file_does_not_establish_modem_presence_and_wlan_stays_sysfs(self):
        root = self._root()
        calls = []

        def unavailable(argv, timeout=None):
            calls.append((argv, timeout))
            return Run(1, "secret payload", "secret error")

        (root / "ril_0").write_text("stray", encoding="utf-8")
        self.assertEqual(
            watch(root, unavailable),
            ["watch: wlan0 missing", "watch: ril_0 unavailable", "watch: adsp unavailable"],
        )
        self.assertEqual(
            calls[0][0],
            [
                "busctl",
                "--system",
                "--auto-start=no",
                "--allow-interactive-authorization=no",
                "--timeout=5s",
                "--quiet",
                "call",
                "org.ofono",
                "/ril_0",
                "org.ofono.Modem",
                "GetProperties",
            ],
        )
        self.assertEqual(calls[0][1], 5)
        (root / "sys/class/net/wlan0").mkdir(parents=True)
        self.assertEqual(watch(root, unavailable)[0], "watch: wlan0 present")

    def test_ofono_success_reports_present_without_printing_payload(self):
        root = self._root()

        def available(argv, timeout=None):
            return Run(0, "SECRET-PAYLOAD")

        with patch("builtins.print") as printed:
            for line in watch(root, available):
                print(line)
        self.assertIn("watch: ril_0 present", [call.args[0] for call in printed.call_args_list])
        self.assertNotIn("SECRET-PAYLOAD", repr(printed.call_args_list))

    def test_ofono_timeout_is_unavailable(self):
        root = self._root()

        def timed_out(argv, timeout=None):
            return Run(124, timed_out=True)

        self.assertEqual(watch(root, timed_out)[1], "watch: ril_0 unavailable")

    def test_exact_adsp_match_only_and_duplicate_is_unavailable(self):
        root = self._root()
        state = root / "sys/class/remoteproc/remoteproc0"
        (state / "device/of_node").mkdir(parents=True)
        (state / "device/of_node/compatible").write_bytes(b"qcom,other\0")
        (state / "state").write_text("running\n", encoding="utf-8")

        def failed(*a, **k):
            return Run(1)

        self.assertEqual(watch(root, failed)[-1], "watch: adsp unavailable")
        (state / "device/of_node/compatible").write_bytes(b"qcom,sm8150-adsp-pas\0qcom,other\0")
        self.assertEqual(watch(root, failed)[-1], "watch: adsp ONLINE")
        (state / "state").write_text("suspended\n", encoding="utf-8")
        self.assertEqual(watch(root, failed)[-1], "watch: adsp not ONLINE")
        other = root / "sys/class/remoteproc/remoteproc1"
        (other / "device/of_node").mkdir(parents=True)
        (other / "device/of_node/compatible").write_bytes(b"qcom,sm8150-adsp-pas\0")
        (other / "state").write_text("running\n", encoding="utf-8")
        self.assertEqual(watch(root, failed)[-1], "watch: adsp unavailable")

    def test_the_raw_state_is_not_in_the_line(self):
        root = self._root()
        state = root / "sys/class/remoteproc/remoteproc0"
        (state / "device/of_node").mkdir(parents=True)
        (state / "device/of_node/compatible").write_bytes(b"qcom,sm8150-adsp-pas\0")
        (state / "state").write_text("crashed-SENTINEL\n", encoding="utf-8")
        self.assertNotIn("SENTINEL", "\n".join(watch(root, lambda *a, **k: Run(1))))

    def _root(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        return Path(directory.name)


class Restart(unittest.TestCase):
    def test_wifi_off_then_on(self):
        calls = []

        def runner(argv, timeout=None, stdin=None):
            calls.append(list(argv))
            if argv[:3] == ["nmcli", "radio", "wifi"]:
                return Run(0, "")
            if argv[:4] == ["nmcli", "-t", "-f", "RUNNING,STATE,CONNECTIVITY,WIFI-HW,WIFI,WWAN-HW,WWAN"] and argv[
                4:
            ] == ["general", "status"]:
                return Run(0, "running:connected:full:enabled:enabled:enabled:enabled\n")
            if argv[:3] == ["nmcli", "-t", "general"] and argv[3:] == ["permissions"]:
                return Run(0, "org.freedesktop.NetworkManager.enable-disable-wifi:yes\n")
            return Run(0, "")

        out = Net(runner, env={"OPOS_NETWORK": "1"}).restart_wifi()
        self.assertTrue(out["ok"], out)
        radios = [c for c in calls if c[:3] == ["nmcli", "radio", "wifi"]]
        self.assertEqual(radios, [["nmcli", "radio", "wifi", "off"], ["nmcli", "radio", "wifi", "on"]])

    def test_wifi_failed_off_does_not_turn_radio_on(self):
        calls = []

        def runner(argv, timeout=None, stdin=None):
            calls.append(list(argv))
            if argv == ["nmcli", "radio", "wifi", "off"]:
                return Run(1, "off failed")
            if argv[:3] == ["nmcli", "radio", "wifi"]:
                return Run(0, "")
            if argv[:4] == ["nmcli", "-t", "general", "permissions"]:
                return Run(0, "org.freedesktop.NetworkManager.enable-disable-wifi:yes\n")
            if argv[:4] == ["nmcli", "-t", "-f", "RUNNING,STATE,CONNECTIVITY,WIFI-HW,WIFI,WWAN-HW,WWAN"]:
                return Run(0, "running:connected:full:enabled:enabled:enabled:enabled\n")
            return Run(0, "")

        out = Net(runner, env={"OPOS_NETWORK": "1"}).restart_wifi()
        self.assertFalse(out["ok"], out)
        radios = [c for c in calls if c[:3] == ["nmcli", "radio", "wifi"]]
        self.assertEqual(radios, [["nmcli", "radio", "wifi", "off"]])

    def test_modem_offline_then_online_and_a_missing_tool(self):
        calls = []

        def runner(argv, timeout=None, stdin=None):
            calls.append(list(argv))
            return Run(0, "")

        out = Net(runner, env={"OPOS_NETWORK": "1"}).restart_modem()
        self.assertTrue(out["ok"], out)
        self.assertEqual(
            calls,
            [
                [
                    "gdbus",
                    "call",
                    "--system",
                    "--dest",
                    "org.ofono",
                    "--object-path",
                    "/ril_0",
                    "--method",
                    "org.ofono.Modem.SetProperty",
                    "Online",
                    "<false>",
                ],
                [
                    "gdbus",
                    "call",
                    "--system",
                    "--dest",
                    "org.ofono",
                    "--object-path",
                    "/ril_0",
                    "--method",
                    "org.ofono.Modem.SetProperty",
                    "Online",
                    "<true>",
                ],
            ],
        )
        missing = Net(lambda *a: Run(127, missing=True), env={"OPOS_NETWORK": "1"}).restart_modem()
        self.assertFalse(missing["ok"])
        self.assertIn("not installed", missing["error"])
