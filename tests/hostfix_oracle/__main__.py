# SPDX-License-Identifier: GPL-3.0-or-later
import os
import sys
from importlib import import_module

_COMMAND = f"python3 -m {__package__}"


def _write_all(fd, data):
    view = memoryview(data)
    while view:
        written = os.write(fd, view)
        if written == 0:
            raise OSError("write made no progress")
        view = view[written:]


def _fail(message):
    line = " ".join(message.splitlines()).encode("ascii", "backslashreplace") + b"\n"
    try:
        _write_all(2, line)
    except OSError:
        pass
    sys.exit(2)


def main():
    if len(sys.argv) < 2:
        _fail(f"Usage: {_COMMAND} posture [FILE]")
    cmd = sys.argv[1]
    if cmd not in {"posture", "layout", "inventory"}:
        _fail(f"{_COMMAND}: Unknown command {cmd}")
    try:
        mod = import_module(f".{cmd}", package=__package__)
    except Exception as e:
        _fail(f"{_COMMAND}: Failed to import module: {e}")
    try:
        out = mod.run_cli(*sys.argv[2:])
    except Exception as e:
        _fail(f"{_COMMAND}: Error running CLI: {e}")
    try:
        _write_all(1, out.encode("ascii"))
    except OSError as e:
        _fail(f"{_COMMAND}: Error writing stdout: {e}")


if __name__ == "__main__":
    main()
