#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later

set -euo pipefail

die() { printf 'mmdebstrap-check-inrelease: %s\n' "$*" >&2; exit 1; }

root=${1:?target root required}
[ -d "$root" ] && [ ! -L "$root" ] || die "target root is missing or a symlink: $root"
: "${OPOS_DROIDIAN_INRELEASE_NAME:?}" "${OPOS_DEBIAN_INRELEASE_NAME:?}" "${OPOS_DROIDIAN_INRELEASE_SHA256:?}"

# Both hooks run before mmdebstrap cleans APT's lists.
for dir in var var/lib var/lib/apt var/lib/apt/lists; do
  [ ! -L "$root/$dir" ] || die "APT lists directory is a symlink: $root/$dir"
done
lists="$root/var/lib/apt/lists"
shopt -s nullglob
inrelease=""
for file in "$lists/"*_InRelease; do
  [ "${file##*/}" != "$OPOS_DEBIAN_INRELEASE_NAME" ] || continue
  [ -z "$inrelease" ] || die "ambiguous Droidian InRelease in APT lists: $inrelease and $file"
  inrelease="$file"
done
if [ "$inrelease" != "$lists/$OPOS_DROIDIAN_INRELEASE_NAME" ] ||
  [ ! -f "$inrelease" ] || [ -L "$inrelease" ]; then
  die "missing Droidian InRelease in APT lists: $OPOS_DROIDIAN_INRELEASE_NAME"
fi

apt_sha="$(sha256sum < "$inrelease")"
apt_sha="${apt_sha%% *}"
if [ "$apt_sha" != "$OPOS_DROIDIAN_INRELEASE_SHA256" ]; then
  message="APT Droidian InRelease sha256 mismatch (pinned $OPOS_DROIDIAN_INRELEASE_SHA256, used $apt_sha)"
  [ "${OPOS_ALLOW_REPO_DRIFT:-0}" = 1 ] || die "$message"
  printf 'mmdebstrap-check-inrelease: WARNING: %s (DRIFT allowed by OPOS_ALLOW_REPO_DRIFT=1)\n' "$message" >&2
fi

if [ "${2:-}" = --print-hash ]; then
  printf '%s\n' "$apt_sha"
fi
