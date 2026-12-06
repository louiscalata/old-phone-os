#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builder inputs: OPOS_OVERLAY_DIR, OPOS_BUILD_ID, OPOS_VERSION, OPOS_REVISION,
# OPOS_SOURCE_DATE_EPOCH, OPOS_REPOSITORY_URL.

set -euo pipefail

die() { printf 'mmdebstrap-customize: %s\n' "$*" >&2; exit 1; }

root=${1:?target root required}
[ -d "$root" ] || die "target root missing: $root"
: "${OPOS_OVERLAY_DIR:?}" "${OPOS_BUILD_ID:?}" "${OPOS_VERSION:?}" "${OPOS_REVISION:?}" \
  "${OPOS_SOURCE_DATE_EPOCH:?}" "${OPOS_REPOSITORY_URL:?}" "${OPOS_APT_INRELEASE_SHA_FILE:?}" \
  "${OPOS_DROIDIAN_INRELEASE_NAME:?}" "${OPOS_DEBIAN_INRELEASE_NAME:?}" "${OPOS_DROIDIAN_INRELEASE_SHA256:?}"

# APT's lists are still present here, before mmdebstrap cleans the rootfs.
lists="$root/var/lib/apt/lists"
shopt -s nullglob
inrelease=""
for file in "$lists/"*_InRelease; do
  [ "${file##*/}" != "$OPOS_DEBIAN_INRELEASE_NAME" ] || continue
  [ -z "$inrelease" ] || die "ambiguous Droidian InRelease in APT lists: $inrelease and $file"
  inrelease="$file"
done
shopt -u nullglob
if [ "$inrelease" != "$lists/$OPOS_DROIDIAN_INRELEASE_NAME" ] ||
  [ ! -f "$inrelease" ] || [ -L "$inrelease" ]; then
  die "missing Droidian InRelease in APT lists: $OPOS_DROIDIAN_INRELEASE_NAME"
fi
apt_sha="$(sha256sum < "$inrelease")"
apt_sha="${apt_sha%% *}"
if [ "$apt_sha" != "$OPOS_DROIDIAN_INRELEASE_SHA256" ]; then
  message="APT Droidian InRelease sha256 mismatch (pinned $OPOS_DROIDIAN_INRELEASE_SHA256, used $apt_sha)"
  [ "${OPOS_ALLOW_REPO_DRIFT:-0}" = 1 ] || die "$message"
  printf 'mmdebstrap-customize: WARNING: %s (DRIFT allowed by OPOS_ALLOW_REPO_DRIFT=1)\n' "$message" >&2
fi
printf '%s\n' "$apt_sha" > "$OPOS_APT_INRELEASE_SHA_FILE"

vendor=usr/lib/systemd/system
for file in usr/lib/os-release "$vendor/opos.target" \
  "$vendor/opos-kiosk.service" "$vendor/opos-link.service" "$vendor/opos-state.service"; do
  [ -f "$OPOS_OVERLAY_DIR/$file" ] || die "overlay input missing: $file"
done

cp -a --no-preserve=ownership -- "$OPOS_OVERLAY_DIR/." "$root/"
find "$OPOS_OVERLAY_DIR" -mindepth 1 -printf '%P\0' |
  while IFS= read -r -d '' file; do
    chown -h root:root -- "$root/$file"
    if [ -L "$root/$file" ]; then
      :
    elif [ -d "$root/$file" ]; then
      chmod 0755 -- "$root/$file"
    elif [ -f "$root/$file" ] && [ -x "$OPOS_OVERLAY_DIR/$file" ]; then
      chmod 0755 -- "$root/$file"
    else
      chmod 0644 -- "$root/$file"
    fi
  done

admin="$root/etc/systemd/system"
mkdir -p "$root/etc/opos" "$admin/opos.target.wants"
python3 -I - "$root" <<'PY'
import json
import os
from pathlib import Path
import sys

root = Path(sys.argv[1])
build_id = os.environ["OPOS_BUILD_ID"]
if "\n" in build_id or "\r" in build_id:
    sys.exit("mmdebstrap-customize: OPOS_BUILD_ID must fit on one os-release line")
manifest = {
    "format": 1,
    "build_id": build_id,
    "version": os.environ["OPOS_VERSION"],
    "revision": os.environ["OPOS_REVISION"],
    "source_date_epoch": int(os.environ["OPOS_SOURCE_DATE_EPOCH"]),
    "repository_url": os.environ["OPOS_REPOSITORY_URL"],
}
os_release = root / "usr/lib/os-release"
template = os_release.read_text(encoding="utf-8")
if "BUILD_ID=@BUILD_ID@" not in template.splitlines():
    sys.exit(f"mmdebstrap-customize: missing BUILD_ID placeholder in {os_release}")
quoted = '"' + "".join("\\" + char if char in '\\"$`' else char for char in build_id) + '"'
os_release.write_text(template.replace("BUILD_ID=@BUILD_ID@", "BUILD_ID=" + quoted), encoding="utf-8")
(root / "etc/opos/image.json").write_text(json.dumps(manifest) + "\n", encoding="utf-8")
PY

ln -sfn -- ../usr/lib/os-release "$root/etc/os-release"
ln -sfn -- ../../../usr/lib/systemd/system/opos.target "$admin/default.target"
for svc in opos-kiosk opos-link opos-state; do
  ln -sfn -- "../../../../usr/lib/systemd/system/$svc.service" "$admin/opos.target.wants/$svc.service"
done
