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

TMP_RAW="$(mktemp -d "${TMPDIR:-/tmp}/opos-verify.XXXXXX")"
TMP="$(cd -- "$TMP_RAW" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT

BUILD_ID="test-2026-01-01"

make_good() {
  local root="$1" svc os_release replacement entry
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
    "format": 2,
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
  for svc in opos-kiosk opos-linkd opos-state; do
    ln -sfn "../../../../usr/lib/systemd/system/$svc.service" "$root/etc/systemd/system/opos.target.wants/$svc.service"
  done
  mkdir -p "$root/var/lib/dpkg"
  cat > "$root/var/lib/dpkg/status" <<EOF
Package: systemd
Status: install ok installed
Version: 1

EOF
  while IFS= read -r entry || [[ -n "$entry" ]]; do
    entry="${entry%%#*}"
    entry="${entry#"${entry%%[![:space:]]*}"}"
    entry="${entry%"${entry##*[![:space:]]}"}"
    [[ "$entry" == *=* ]] || continue
    printf '\nPackage: %s\nStatus: install ok installed\nVersion: %s\n' \
      "${entry%%=*}" "${entry#*=}" >> "$root/var/lib/dpkg/status"
  done < "${VERIFY%/*}/packages.txt"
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

good_root="$TMP/good"
make_good "$good_root"
expect_pass "$good_root"

# Check each pin independently, including an absent, unconfigured or ambiguous package.
status_file="$good_root/var/lib/dpkg/status"
cp "$status_file" "$TMP/pinned-status"
while IFS= read -r pin; do
  [[ "$pin" == *=* && "$pin" != \#* ]] || continue
  pkg="${pin%%=*}"
  expected="${pin#*=}"
  awk -v wanted="$pkg" '
    /^Package:/ { pkg = $2 }
    /^Version:/ && pkg == wanted { $0 = "Version: 999-wrong" }
    { print }
  ' "$TMP/pinned-status" > "$status_file"
  expect_fail "$good_root" "package $pkg expected version $expected, actual version 999-wrong"
done < "${VERIFY%/*}/packages.txt"
expected='0.31.0-1+droidian2+z1+git20230909202503.ebd4822.next.production'
for defect in missing unpacked config-files no-version duplicate-version duplicate-package; do
  awk -v defect="$defect" '
    BEGIN { RS = ""; ORS = "\n\n" }
    /^Package: phoc\n/ {
      if (defect == "missing") next
      if (defect == "unpacked") sub(/install ok installed/, "install ok unpacked")
      if (defect == "config-files") sub(/install ok installed/, "deinstall ok config-files")
      if (defect == "no-version") sub(/\nVersion:[^\n]*/, "")
      if (defect == "duplicate-version") $0 = $0 "\nVersion: 999-wrong"
      if (defect == "duplicate-package") print
    }
    { print }
  ' "$TMP/pinned-status" > "$status_file"
  expect_fail "$good_root" "package phoc expected version $expected, actual version"
done
cp "$TMP/pinned-status" "$status_file"
expect_pass "$good_root"
printf 'PASS: matching pins accepted; each wrong version and missing or incomplete pins rejected\n'

# Each old identity must fail independently, even alongside the renamed service.
for entry in unit-name unit-reference unit-user unit-group unit-state sysuser membership tmpfile; do
  case "$entry" in
    unit-name) path=usr/lib/systemd/system/opos-link.service; content='[Unit]' ;;
    unit-reference) path=etc/systemd/system/stale.service; content='After=opos-link.service' ;;
    unit-user) path=etc/systemd/system/stale.service; content='User=opos-link' ;;
    unit-group) path=etc/systemd/system/stale.service; content='Group=opos-link' ;;
    unit-state) path=etc/systemd/system/stale.service; content='StateDirectory=opos-link' ;;
    sysuser) path=usr/lib/sysusers.d/stale.conf; content='u opos-link - "Old service" /var/lib/opos-link /usr/sbin/nologin' ;;
    membership) path=usr/lib/sysusers.d/stale.conf; content='m opos-link plugdev' ;;
    tmpfile) path=usr/lib/tmpfiles.d/stale.conf; content='d /var/lib/opos-state 0750 root opos-link - -' ;;
  esac
  printf '%s\n' "$content" > "$good_root/$path"
  expect_fail "$good_root" 'link-identity stale opos-link'
  rm -- "$good_root/$path"
  printf 'PASS: stale link identity rejected in %s\n' "$entry"
done
ln -s /dev/null "$good_root/etc/systemd/system/opos-link.service"
expect_fail "$good_root" 'link-identity stale opos-link'
rm -- "$good_root/etc/systemd/system/opos-link.service"
ln -s /usr/lib/systemd/system/opos-link.service "$good_root/etc/systemd/system/stale.service"
expect_fail "$good_root" 'link-identity stale opos-link'
rm -- "$good_root/etc/systemd/system/stale.service"
printf 'PASS: stale link unit names and symlink targets rejected\n'

cat > "$good_root/etc/systemd/system/identity-boundaries.service" <<'EOF'
[Service]
User=opos-linkd
Environment=PROTOCOL=opos-link-v1 CODE=opos-link-v1-code REPLY=opos-link-v1-reply
# Historical identity: opos-link
EOF
expect_pass "$good_root"
rm -- "$good_root/etc/systemd/system/identity-boundaries.service"
printf 'PASS: new identity, protocol strings and comments are accepted\n'

chmod 0700 "$good_root"
expect_fail "$good_root" 'rootfs top directory mode must be 0755'
chmod 0755 "$good_root"
printf 'PASS: rootfs top directory mode must be 0755\n'

for path in etc/opos etc/opos/image.json etc/systemd/system/opos.target.wants; do
  kind=directory
  mode=0755
  if [[ "$path" == */image.json ]]; then
    kind='regular file'
    mode=0644
  fi
  target="$good_root/$path"
  message="$path must be a $kind with mode $mode"
  chmod 0700 "$target"
  expect_fail "$good_root" "$message"
  chmod "$mode" "$target"

  mv "$target" "$target.real"
  ln -s "${target##*/}.real" "$target"
  expect_fail "$good_root" "$message"
  rm "$target"
  mv "$target.real" "$target"
  printf 'PASS: %s rejects a wrong mode and a symlink\n' "$path"
done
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

for defect in missing-key wrong-type mismatched-id format-1 format-true format-float; do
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
elif sys.argv[2] == "format-1":
    data["format"] = 1
elif sys.argv[2] == "format-true":
    data["format"] = True
elif sys.argv[2] == "format-float":
    data["format"] = 2.0
else:
    data["build_id"] = "different-build"
path.write_text(json.dumps(data) + "\n", encoding="utf-8")
PY
  expect_fail "$root" image.json
  if [[ "$defect" == format-* ]]; then
    expect_fail "$root" 'format must be integer 2'
  fi
done

# Published build records are siblings of rootfs; overlay-only fixtures above
# intentionally exercise the existing no-record checks.
record="$TMP/build-record.txt"
printf 'kiosk=placeholder\nsettings=not-installed\n' > "$record"
expect_pass "$good_root"
output=$(bash "$VERIFY" "$good_root")
grep -Fxq 'INFO kiosk=placeholder' <<< "$output"
grep -Fxq 'INFO settings=not-installed' <<< "$output"
actual_uid=$(python3 -I -c 'import os; print(os.getuid())')
fixture="$TMP/binary-fixture"
printf 'verified binary fixture\n' > "$fixture"
digest=$(python3 -I -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$fixture")
bytes=$(wc -c < "$fixture" | tr -d '[:space:]')

for label in kiosk settings; do
  printf 'kiosk=placeholder\nsettings=not-installed\n' > "$record"
  case "$label" in
    kiosk) path="$good_root/usr/lib/opos/bin/opos-kiosk" ;;
    settings) path="$good_root/usr/libexec/opos/opos-settings" ;;
  esac
  mkdir -p "${path%/*}"
  chmod 0755 "${path%/*}"
  cp "$fixture" "$path"
  chmod 0755 "$path"
  expect_fail "$good_root" "$label=.*but binary exists"
  if [ "$actual_uid" = 0 ]; then
    chown 0:0 "$path" "${path%/*}"
  fi
  value="installed sha256=$digest bytes=$bytes"
  if [ "$label" = kiosk ]; then
    value="$value source_commit=75dd5dbb91b337bedc4be99e936ae6875aa62e61 artifact_run=48133893169"
    printf 'kiosk=%s\nsettings=not-installed\n' "$value" > "$record"
  else
    printf 'kiosk=placeholder\nsettings=%s\n' "$value" > "$record"
  fi
  if [ "$actual_uid" = 0 ]; then
    expect_pass "$good_root"
    for ownership in 1:0 0:1; do
      chown "$ownership" "$path"
      expect_fail "$good_root" "$label owner must be root:root"
    done
    chown 0:0 "$path"
  else
    expect_fail "$good_root" "$label owner must be root:root"
    printf 'INFO: %s root-owned success case requires root; non-root ownership refusal checked\n' "$label"
  fi
  chmod 0700 "$path"
  expect_fail "$good_root" "$label mode must be 0755"
  chmod 0755 "$path"
  printf 'VERIFIED binary fixture\n' > "$path"
  expect_fail "$good_root" "$label SHA-256 mismatch"
  printf 'short\n' > "$path"
  expect_fail "$good_root" "$label byte size mismatch"
  cp "$fixture" "$path"
  mv "$path" "$path.real"
  ln -s "$path.real" "$path"
  expect_fail "$good_root" "$label must be a regular file, not a symlink"
  rm "$path"
  mkdir "$path"
  expect_fail "$good_root" "$label must be a regular file, not a symlink"
  rmdir "$path"
  expect_fail "$good_root" 'binaries.*No such file'
  mv "$path.real" "$path"
  if [ "$label" = settings ] && [ "$actual_uid" = 0 ]; then
    chmod 0700 "${path%/*}"
    expect_fail "$good_root" 'settings directory must be 0755 root:root'
    chmod 0755 "${path%/*}"
    chown 0:1 "${path%/*}"
    expect_fail "$good_root" 'settings directory must be 0755 root:root'
    chown 0:0 "${path%/*}"
  fi
  mv "${path%/*}" "${path%/*}.real"
  ln -s "${path%/*}.real" "${path%/*}"
  expect_fail "$good_root" "$label has symlink parent"
  rm "${path%/*}"
  mv "${path%/*}.real" "${path%/*}"
  rm "$path"
  printf 'PASS: %s record checks reject altered bytes, metadata, missing files and symlinks\n' "$label"
done
printf 'kiosk=placeholder\nsettings=not-installed\nkiosk=placeholder\n' > "$record"
expect_fail "$good_root" 'expected one kiosk entry'
printf 'kiosk=installed sha256=UNSET bytes=UNSET\nsettings=not-installed\n' > "$record"
expect_fail "$good_root" 'invalid kiosk entry'
printf 'kiosk=placeholder\n' > "$record"
expect_fail "$good_root" 'expected one settings entry'
rm "$record"
if bash "$VERIFY" "$good_root" "$record" > "$TMP/explicit-record.log" 2>&1; then
  echo 'FAIL missing explicit build record accepted' >&2
  exit 1
fi
grep -q '^FAIL binaries ' "$TMP/explicit-record.log"

echo "All checks passed"
