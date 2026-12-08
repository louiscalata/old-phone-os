#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builder inputs: OPOS_OVERLAY_DIR, OPOS_BUILD_ID, OPOS_VERSION, OPOS_REVISION,
# OPOS_SOURCE_DATE_EPOCH, OPOS_REPOSITORY_URL, optional OPOS_BINARY_STAGE.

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
wants = admin / "opos.target.wants"
links = {
    Path("etc/os-release"): "../usr/lib/os-release",
    admin / "default.target": "../../../usr/lib/systemd/system/opos.target",
}
services = ("opos-kiosk", "opos-linkd", "opos-state")
for service in services:
    unit = f"{service}.service"
    links[wants / unit] = f"../../../../usr/lib/systemd/system/{unit}"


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


def set_metadata(path, mode=None):
    subprocess.run(["chown", "-h", "root:root", str(path)], check=True)
    if mode is not None:
        path.chmod(mode)


def ensure_directory(path):
    if not path.is_dir():
        ensure_directory(path.parent)
        path.mkdir()
        set_metadata(path, 0o755)


# Validate the entire destination tree before removing links or copying files.
entries = list(overlay_entries(overlay))
for relative, mode in entries:
    if not (stat.S_ISDIR(mode) or stat.S_ISREG(mode) or stat.S_ISLNK(mode)):
        die(f"unsupported overlay entry: {relative}")
    check_destination(root, relative, directory=stat.S_ISDIR(mode))
for relative in (release, image, *links):
    check_destination(root, relative)
    check_destination(overlay, relative)

# Only build-rootfs supplies this private directory of already verified bytes.
binaries = []
stage = os.environ.get("OPOS_BINARY_STAGE")
if stage:
    for name, relative in (
        ("opos-kiosk", Path("usr/lib/opos/bin/opos-kiosk")),
        ("opos-settings", Path("usr/libexec/opos/opos-settings")),
    ):
        source = Path(stage) / name
        if not source.exists() and not source.is_symlink():
            continue
        if source.is_symlink() or not source.is_file():
            die(f"staged binary must be a regular file: {source}")
        check_destination(root, relative)
        check_destination(root, relative.parent, directory=True)
        binaries.append((source, relative))

for relative in (release, vendor / "opos.target", *(vendor / f"{svc}.service" for svc in services)):
    source = overlay / relative
    if source.is_symlink() or not source.is_file():
        die(f"overlay input missing or not a regular file: {relative}")

build_id = os.environ["OPOS_BUILD_ID"]
if "\n" in build_id or "\r" in build_id:
    die("OPOS_BUILD_ID must fit on one os-release line")
manifest = {
    "format": 2,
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

# Copy overlay entries without replacing existing directory metadata.
set_metadata(root, 0o755)
for relative, mode in entries:
    destination = root / relative
    # Detach file destinations and symlinks before copying.
    if destination.is_symlink() or not stat.S_ISDIR(mode):
        destination.unlink(missing_ok=True)
    if stat.S_ISDIR(mode):
        ensure_directory(destination)
    else:
        subprocess.run(["cp", "-a", str(overlay / relative), str(destination)], check=True)
        set_metadata(destination, None if stat.S_ISLNK(mode) else (0o755 if mode & 0o111 else 0o644))

for source, relative in binaries:
    destination = root / relative
    ensure_directory(destination.parent)
    if relative.parent == Path("usr/libexec/opos"):
        set_metadata(destination.parent, 0o755)
    destination.unlink(missing_ok=True)
    subprocess.run(["cp", str(source), str(destination)], check=True)
    set_metadata(destination, 0o755)

(root / release).write_text(template.replace("BUILD_ID=@BUILD_ID@", "BUILD_ID=" + quoted), encoding="utf-8")
for relative in (image.parent, wants):
    # These directories belong to OPOS even if they were already present.
    directory = root / relative
    ensure_directory(directory.parent)
    directory.mkdir(exist_ok=True)
    set_metadata(directory, 0o755)

manifest_path = root / image
manifest_path.unlink(missing_ok=True)
manifest_path.write_text(json.dumps(manifest) + "\n", encoding="utf-8")
set_metadata(manifest_path, 0o644)
for relative, target in links.items():
    destination = root / relative
    destination.unlink(missing_ok=True)
    destination.symlink_to(target)
    set_metadata(destination)
PY

printf '%s\n' "$apt_sha" > "$OPOS_APT_INRELEASE_SHA_FILE"
