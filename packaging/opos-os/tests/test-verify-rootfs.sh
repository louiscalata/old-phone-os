#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
# Keep the workspace usable under any caller umask and create fixtures restrictively.
umask 077

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$SCRIPT_DIR/../../.."
OVERLAY="$REPO_ROOT/packaging/opos-os/overlay"
VERIFY="$REPO_ROOT/packaging/opos-os/build/verify-rootfs.sh"

if [ ! -f "$VERIFY" ]; then
  echo "verify-rootfs.sh not found at $VERIFY" >&2
  exit 1
fi

TMP_RAW="$(mktemp -d)"
TMP="$(cd -- "$TMP_RAW" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT

BUILD_ID="test-2026-01-01"

make_good() {
  local root="$1" svc os_release replacement
  mkdir -p "$root"
  cp -a "$OVERLAY"/. "$root"/
  chmod 0755 "$root"
  chmod +x "$root/usr/lib/opos/bin/"{opos-run,opos-session,opos-placeholder}

  os_release="$root/usr/lib/os-release"
  replacement=$(mktemp "$TMP/os-release.XXXXXX")
  sed "s/@BUILD_ID@/\"$BUILD_ID\"/" "$os_release" > "$replacement"
  cat "$replacement" > "$os_release"
  rm -f "$replacement"

  mkdir -p "$root/etc/opos" "$root/etc/systemd/system/opos.target.wants"
  ln -sfn "../usr/lib/os-release" "$root/etc/os-release"
  python3 -I - "$root/etc/opos/image.json" "$BUILD_ID" <<'PY'
import json
from pathlib import Path
import sys

manifest = {
    "format": 1,
    "build_id": sys.argv[2],
    "version": "0.1-test",
    "revision": "deadbeef",
    "source_date_epoch": 1234567890,
    "repository_url": "https://fortheloveof.studio/code/old-phone-os/",
}
Path(sys.argv[1]).write_text(json.dumps(manifest) + "\n", encoding="utf-8")
PY
  chmod 0755 "$root/etc/opos" "$root/etc/systemd/system/opos.target.wants"
  chmod 0644 "$root/etc/opos/image.json"
  ln -sfn "../../../usr/lib/systemd/system/opos.target" "$root/etc/systemd/system/default.target"
  for svc in opos-kiosk opos-link opos-state; do
    ln -sfn "../../../../usr/lib/systemd/system/$svc.service" "$root/etc/systemd/system/opos.target.wants/$svc.service"
  done
  mkdir -p "$root/var/lib/dpkg"
  cat > "$root/var/lib/dpkg/status" <<EOF
Package: systemd
Status: install ok installed
Version: 1

Package: phoc
Status: install ok installed
Version: 0.1
EOF
}

expect_pass() {
  local root="$1" output
  if ! output=$(bash "$VERIFY" "$root" 2>&1) ||
    ! grep -q '^PASS ' <<< "$output" || grep -q '^FAIL ' <<< "$output"; then
    printf '%s unexpectedly failed\n%s\n' "$root" "$output" >&2
    exit 1
  fi
}

expect_fail() {
  local root="$1" output pattern
  shift
  if output=$(bash "$VERIFY" "$root" 2>&1); then
    printf '%s unexpectedly passed\n%s\n' "$root" "$output" >&2
    exit 1
  fi
  for pattern in "$@"; do
    if ! grep -qi "^FAIL .*$pattern" <<< "$output"; then
      printf '%s missing failure for %s\n%s\n' "$root" "$pattern" "$output" >&2
      exit 1
    fi
  done
}

expect_fail_line() {
  local root="$1" name="$2" expected="$3" output status=0
  output=$(bash "$VERIFY" "$root" 2>&1) || status=$?
  if [ "$status" -ne 1 ] || ! grep -Fxq -- "$expected" <<< "$output"; then
    printf '%s returned %s (expected exit 1 and line: %s)\n%s\n' \
      "$name" "$status" "$expected" "$output" >&2
    exit 1
  fi
  printf 'PASS: %s\n' "$name"
}

good_root="$TMP/good"
make_good "$good_root"
expect_pass "$good_root"
chmod 0700 "$good_root"
expect_fail "$good_root" 'rootfs top directory mode must be 0755'
chmod 0755 "$good_root"
printf 'PASS: rootfs top directory mode must be 0755\n'

for check in opos-dir-mode image-json-mode opos-wants-mode; do
  kind=directory
  mode=0755
  case "$check" in
    opos-dir-mode) path=etc/opos ;;
    image-json-mode) path=etc/opos/image.json; kind='regular file'; mode=0644 ;;
    opos-wants-mode) path=etc/systemd/system/opos.target.wants ;;
  esac
  target="$good_root/$path"
  failure="FAIL $check $path must be a $kind with mode $mode"
  chmod 0700 "$target"
  expect_fail_line "$good_root" "$path rejects wrong mode" "$failure"
  chmod "$mode" "$target"

  mv "$target" "$target.real"
  if [ "$kind" = directory ]; then
    : > "$target"
  else
    mkdir "$target"
  fi
  chmod "$mode" "$target"
  expect_fail_line "$good_root" "$path rejects wrong type with mode $mode" "$failure"
  if [ "$kind" = directory ]; then
    rm "$target"
  else
    rmdir "$target"
  fi

  ln -s "${target##*/}.real" "$target"
  expect_fail_line "$good_root" "$path rejects symlink to correct target" "$failure"
  rm "$target"
  mv "$target.real" "$target"
done
expect_pass "$good_root"

os_release="$good_root/usr/lib/os-release"
cp -p "$os_release" "$os_release.good"
sed 's/^ID=.*/ID=other/' "$os_release.good" > "$os_release"
expect_fail_line "$good_root" 'check c rejects a different os-release ID' \
  "FAIL c missing or invalid ID in $os_release"
mv "$os_release.good" "$os_release"

hostname="$good_root/etc/hostname"
failure="FAIL d missing or invalid hostname in $hostname"
mv "$hostname" "$hostname.good"
expect_fail_line "$good_root" 'check d rejects a missing hostname' "$failure"
cp -p "$hostname.good" "$hostname"
printf 'other\n' > "$hostname"
expect_fail_line "$good_root" 'check d rejects a wrong hostname' "$failure"
mv "$hostname.good" "$hostname"

state_unit="$good_root/usr/lib/systemd/system/opos-state.service"
state_want="$good_root/etc/systemd/system/opos.target.wants/opos-state.service"
state_bin="$good_root/usr/lib/opos/bin/opos-state-mount"
state_failure="FAIL i missing state unit, wanted link or executable: $state_unit $state_want $state_bin"
for bin in opos-run opos-session opos-placeholder opos-state-mount; do
  target="$good_root/usr/lib/opos/bin/$bin"
  failure="FAIL g missing executable $target"
  if [ "$bin" = opos-state-mount ]; then
    failure="$state_failure"
  fi
  mv "$target" "$target.good"
  expect_fail_line "$good_root" "rejects missing $bin" "$failure"
  cp -p "$target.good" "$target"
  chmod a-x "$target"
  expect_fail_line "$good_root" "rejects non-executable $bin" "$failure"
  mv "$target.good" "$target"
done

# Keep the wanted link resolvable while testing the missing vendor unit in isolation.
mv "$state_unit" "$state_unit.good"
ln -sfn '../../../../usr/lib/systemd/system/opos-state.service.good' "$state_want"
[ -e "$state_want" ]
expect_fail_line "$good_root" 'check i rejects a missing state unit' "$state_failure"
mv "$state_unit.good" "$state_unit"
ln -sfn '../../../../usr/lib/systemd/system/opos-state.service' "$state_want"
mv "$state_want" "$state_want.good"
expect_fail_line "$good_root" 'check i rejects a missing state wanted link' "$state_failure"
mv "$state_want.good" "$state_want"
expect_pass "$good_root"

bad_root="$TMP/bad"
cp -a "$good_root" "$bad_root"
cat >> "$bad_root/var/lib/dpkg/status" <<EOF

Package: phosh
Status: install ok installed
Version: 0.1
EOF
rm -f "$bad_root/etc/systemd/system/default.target"
expect_fail "$bad_root" default phosh

status_file="$good_root/var/lib/dpkg/status"
cp "$status_file" "$TMP/good-status"
for status in 'hold ok installed' 'deinstall ok installed' 'install ok unpacked' \
    'install ok half-installed' 'install reinstreq half-configured' 'install ok triggers-awaited' \
    'install ok triggers-pending'; do
  cp "$TMP/good-status" "$status_file"
  printf '\nPackage: phosh\nStatus: %s\n' "$status" >> "$status_file"
  expect_fail "$good_root" 'phosh matches denylist'
  printf 'PASS: denied package with Status: %s is rejected\n' "$status"
done
cp "$TMP/good-status" "$status_file"
printf '\nPackage: phosh\nStatus: deinstall ok config-files\n' >> "$status_file"
expect_pass "$good_root"
printf 'PASS: deinstall ok config-files counts as absent\n'

for status in '' 'Status: install ok' 'Status: install ok other' 'Status: install ok installed extra' \
    $'Status: install ok installed\nStatus: deinstall ok config-files'; do
  cp "$TMP/good-status" "$status_file"
  printf '\nPackage: example\n%s\n' "$status" >> "$status_file"
  expect_fail "$good_root" 'cannot parse'
  printf 'PASS: missing or malformed Status is rejected (%q)\n' "$status"
done
cp "$TMP/good-status" "$status_file"

mkdir -p "$good_root/usr/bin"
ln -s missing-destination "$good_root/usr/bin/waydroid"
expect_fail "$good_root" 'denied executable .*waydroid'
printf 'PASS: check b rejects a dangling waydroid symlink\n'
rm -- "$good_root/usr/bin/waydroid"

units="etc/systemd/system"
ln -s usr/lib "$good_root/lib"
ln -s /dev/null "$good_root/usr/lib/systemd/system/ofono.service"
ln -s /dev/null "$good_root/$units/Phosh.service"
expect_pass "$good_root"
ln -s "../../../../usr/lib/systemd/system/opos-kiosk.service" "$good_root/$units/opos.target.wants/unrelated.service"
expect_pass "$good_root"
ln -s "/etc/systemd/system/Phosh.service" "$good_root/$units/denied-alias.service"
expect_fail "$good_root" denied-alias
rm -f "$good_root/$units/denied-alias.service"
mkdir -p "$good_root/usr/local/lib/systemd/system"
touch "$good_root/usr/local/lib/systemd/system/phosh-extra.service"
expect_fail "$good_root" phosh-extra
rm -f "$good_root/usr/local/lib/systemd/system/phosh-extra.service"

runtime_units="$good_root/run/systemd/system"
mkdir -p "$runtime_units"
touch "$runtime_units/phosh-runtime.service"
expect_fail "$good_root" phosh-runtime
rm -f "$runtime_units/phosh-runtime.service"

stub_dir="$TMP/scan-bin"
mkdir -p "$stub_dir"
cat > "$stub_dir/find" <<'EOF'
#!/bin/sh
if [ "$1" = "$SCAN_ERROR_DIR/" ]; then
  exit 2
fi
exec "$REAL_FIND" "$@"
EOF
chmod +x "$stub_dir/find"
REAL_FIND="$(command -v find)"
PATH="$stub_dir:$PATH" REAL_FIND="$REAL_FIND" SCAN_ERROR_DIR="$runtime_units" \
  expect_fail "$good_root" 'unit scan failed.*run/systemd/system'

for defect in missing-key wrong-type mismatched-id; do
  root="$TMP/$defect"
  cp -a "$good_root" "$root"
  python3 -I - "$root/etc/opos/image.json" "$defect" <<'PY'
import json
from pathlib import Path
import sys

path = Path(sys.argv[1])
data = json.loads(path.read_text(encoding="utf-8"))
if sys.argv[2] == "missing-key":
    del data["revision"]
elif sys.argv[2] == "wrong-type":
    data["source_date_epoch"] = True
else:
    data["build_id"] = "different-build"
path.write_text(json.dumps(data) + "\n", encoding="utf-8")
PY
  expect_fail "$root" image.json
done

echo "All checks passed"
