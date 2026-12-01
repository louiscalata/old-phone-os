# SPDX-License-Identifier: GPL-3.0-or-later
"""Boot watch lines for Wi-Fi, the container radio, and the audio processor.

The lines are present, missing, or not ONLINE. They do not include names, addresses,
or equipment identifiers. Not measured on a phone.
"""

from __future__ import annotations

from pathlib import Path

from .net import run

_OFONO_PROPERTIES = [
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
]
_ADSP_COMPATIBLE = b"qcom,sm8150-adsp-pas"


def _modem_present(runner) -> bool:
    try:
        result = runner(_OFONO_PROPERTIES, timeout=5)
    except (OSError, TimeoutError):
        return False
    return result.rc == 0


def _adsp_state(root: Path) -> str:
    proc = root / "sys/class/remoteproc"
    matches = []
    try:
        entries = sorted(proc.glob("remoteproc*")) if proc.is_dir() else []
    except OSError:
        entries = []
    for entry in entries:
        try:
            compatible = (entry / "device/of_node/compatible").read_bytes()
        except OSError:
            continue
        if _ADSP_COMPATIBLE in compatible.split(b"\0"):
            matches.append(entry)
    if len(matches) != 1:
        return "unavailable"
    try:
        state = (matches[0] / "state").read_text(encoding="ascii").strip().lower()
    except (OSError, UnicodeError):
        return "unavailable"
    if state == "running":
        return "running"
    if state in ("offline", "suspended", "crashed"):
        return "not-running"
    return "unavailable"


def watch(root="/", runner=run) -> list[str]:
    base = Path(root)
    lines = [
        "watch: wlan0 present" if (base / "sys/class/net/wlan0").exists() else "watch: wlan0 missing",
        "watch: ril_0 present" if _modem_present(runner) else "watch: ril_0 unavailable",
    ]
    adsp = _adsp_state(base)
    if adsp == "running":
        lines.append("watch: adsp ONLINE")
    elif adsp == "not-running":
        lines.append("watch: adsp not ONLINE")
    else:
        lines.append("watch: adsp unavailable")
    return lines


def main() -> int:
    for line in watch("/"):
        print(line)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
