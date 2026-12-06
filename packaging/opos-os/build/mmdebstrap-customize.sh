#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builder inputs: OPOS_OVERLAY_DIR, OPOS_BUILD_ID, OPOS_VERSION, OPOS_REVISION,
# OPOS_SOURCE_DATE_EPOCH, OPOS_REPOSITORY_URL.

set -euo pipefail

root=${1:?target root required}
: "${OPOS_OVERLAY_DIR:?}" "${OPOS_BUILD_ID:?}" "${OPOS_VERSION:?}" "${OPOS_REVISION:?}" \
  "${OPOS_SOURCE_DATE_EPOCH:?}" "${OPOS_REPOSITORY_URL:?}" "${OPOS_APT_INRELEASE_SHA_FILE:?}"

script_dir="$(cd -- "$(dirname -- "$0")" && pwd)"
apt_sha="$("$script_dir/mmdebstrap-check-inrelease.sh" "$root" --print-hash)"

python3 -I - "$root" "$OPOS_OVERLAY_DIR" <<'PY'
import json
import os
from pathlib import Path
import stat
import subprocess
import sys

root, overlay = (Path(path).absolute() for path in sys.argv[1:])
vendor = Path("usr/lib/systemd/system")
admin = Path("etc/systemd/system")
release = Path("usr/lib/os-release")
image = Path("etc/opos/image.json")
links = {
    Path("etc/os-release"): "../usr/lib/os-release",
    admin / "default.target": "../../../usr/lib/systemd/system/opos.target",
}
services = ("opos-kiosk", "opos-link", "opos-state")
for service in services:
    unit = f"{service}.service"
    links[admin / "opos.target.wants" / unit] = f"../../../../usr/lib/systemd/system/{unit}"


def die(message):
    sys.exit(f"mmdebstrap-customize: {message}")


def overlay_entries(directory):
    for source in directory.iterdir():
        mode = source.lstat().st_mode
        yield source.relative_to(overlay), mode
        if stat.S_ISDIR(mode):
            yield from overlay_entries(source)


def check_destination(base, relative, directory=False):
    for parent in reversed(relative.parents):
        path = base / parent
        if path.is_symlink():
            die(f"symlink parent: {path}")
        if path.exists() and not path.is_dir():
            die(f"parent is not a directory: {path}")
    path = base / relative
    if not path.is_symlink() and path.exists() and path.is_dir() != directory:
        die(f"destination has the wrong type: {path}")


# Validate the entire destination tree before removing links or copying files.
entries = list(overlay_entries(overlay))
for relative, mode in entries:
    if not (stat.S_ISDIR(mode) or stat.S_ISREG(mode) or stat.S_ISLNK(mode)):
        die(f"unsupported overlay entry: {relative}")
    check_destination(root, relative, directory=stat.S_ISDIR(mode))
for relative in (release, image, *links):
    check_destination(root, relative)
    check_destination(overlay, relative)

for relative in (release, vendor / "opos.target", *(vendor / f"{svc}.service" for svc in services)):
    source = overlay / relative
    if source.is_symlink() or not source.is_file():
        die(f"overlay input missing or not a regular file: {relative}")

build_id = os.environ["OPOS_BUILD_ID"]
if "\n" in build_id or "\r" in build_id:
    die("OPOS_BUILD_ID must fit on one os-release line")
manifest = {
    "format": 1,
    "build_id": build_id,
    "version": os.environ["OPOS_VERSION"],
    "revision": os.environ["OPOS_REVISION"],
    "source_date_epoch": int(os.environ["OPOS_SOURCE_DATE_EPOCH"]),
    "repository_url": os.environ["OPOS_REPOSITORY_URL"],
}
template = (overlay / release).read_text(encoding="utf-8")
if "BUILD_ID=@BUILD_ID@" not in template.splitlines():
    die(f"missing BUILD_ID placeholder in {overlay / release}")
quoted = '"' + "".join("\\" + char if char in '\\"$`' else char for char in build_id) + '"'

# Detach existing non-directory entries so the copy cannot write through links.
for relative, mode in entries:
    destination = root / relative
    if destination.is_symlink() or not stat.S_ISDIR(mode):
        destination.unlink(missing_ok=True)
subprocess.run(["cp", "-a", f"{overlay}/.", f"{root}/"], check=True)

subprocess.run(["chown", "-h", "root:root", str(root)], check=True)
root.chmod(0o755)
for relative, mode in entries:
    destination = root / relative
    subprocess.run(["chown", "-h", "root:root", str(destination)], check=True)
    if not stat.S_ISLNK(mode):
        destination.chmod(0o755 if stat.S_ISDIR(mode) or mode & 0o111 else 0o644)

(root / release).write_text(template.replace("BUILD_ID=@BUILD_ID@", "BUILD_ID=" + quoted), encoding="utf-8")
manifest_path = root / image
manifest_path.parent.mkdir(parents=True, exist_ok=True)
manifest_path.unlink(missing_ok=True)
manifest_path.write_text(json.dumps(manifest) + "\n", encoding="utf-8")
for relative, target in links.items():
    destination = root / relative
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.unlink(missing_ok=True)
    destination.symlink_to(target)
PY

printf '%s\n' "$apt_sha" > "$OPOS_APT_INRELEASE_SHA_FILE"
