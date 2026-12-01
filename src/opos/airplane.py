# SPDX-License-Identifier: GPL-3.0-or-later
"""Airplane mode for phy0 and hci0, plus a confirm when Wi-Fi is the only route.

USB and other radios are left alone. Previous soft-block states are remembered
so a later restore can put them back. Not measured on a phone.
"""

from __future__ import annotations

TARGETS = ("phy0", "hci0")


def parse_rfkill(text: str) -> list[dict]:
    devices = []
    current = None
    for raw in text.splitlines():
        line = raw.rstrip()
        if line and not line.startswith((" ", "\t")) and ":" in line:
            number, _, rest = line.partition(":")
            name = rest.split(":")[0].strip()
            current = {"index": number.strip(), "name": name, "soft": None}
            devices.append(current)
            continue
        if current is not None:
            label, separator, value = line.partition(":")
            if separator and label.strip().lower() == "soft blocked":
                value = value.strip().lower()
                if value in ("yes", "no"):
                    current["soft"] = value == "yes"
    return devices


def engage_plan(text: str, modem_path: str = "/ril_0", *, modem_online: bool | None = None) -> dict:
    """Plan radio blocks and, when known, take the modem offline while saving its prior state."""
    radios = []
    commands = []
    for device in parse_rfkill(text):
        if device["name"] not in TARGETS:
            continue
        radios.append({"index": device["index"], "name": device["name"], "soft": device["soft"]})
        if device["soft"] is False:
            commands.append(["rfkill", "block", device["index"]])
    saved = {"radios": radios, "modem_online": modem_online}
    if isinstance(modem_online, bool):
        commands.append(_modem_online_command(modem_path, False))
    return {"saved": saved, "commands": commands}


def _modem_online_command(modem_path: str, online: bool) -> list[str]:
    value = "<true>" if online else "<false>"
    return [
        "gdbus",
        "call",
        "--system",
        "--dest",
        "org.ofono",
        "--object-path",
        modem_path,
        "--method",
        "org.ofono.Modem.SetProperty",
        "Online",
        value,
    ]


def restore_plan(saved, modem_path: str = "/ril_0") -> list[list[str]]:
    """Restore only radio and modem states saved as known before airplane mode."""
    commands = []
    state = saved if isinstance(saved, dict) else {}
    radios = state.get("radios", saved if isinstance(saved, list) else [])
    for device in radios or []:
        if device.get("name") in TARGETS and device.get("soft") is False:
            commands.append(["rfkill", "unblock", device["index"]])
    modem_online = state.get("modem_online")
    if isinstance(modem_online, bool):
        commands.append(_modem_online_command(modem_path, modem_online))
    return commands


def confirm_reason(action: str, status: dict) -> str | None:
    """A sentence when Forget or Wi-Fi off would drop the only route. USB counts as another route."""
    if action not in ("forget", "wifi-off"):
        return None
    wifi = (status.get("wifi") or {}).get("state") == "connected"
    usb_up = (status.get("usb") or {}).get("state") == "up"
    data_on = (status.get("data") or {}).get("state") == "on"
    if wifi and not usb_up and not data_on:
        return "Wi-Fi is the only route. Confirm before turning it off."
    return None
