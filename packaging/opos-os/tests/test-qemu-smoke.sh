#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later

set -euo pipefail

SMOKE="$(cd -- "$(dirname -- "$0")/../build" && pwd -P)/qemu-smoke.sh"
TMP="$(mktemp -d)"
trap 'rm -rf -- "$TMP"' EXIT
STUBS="$TMP/bin"
mkdir -p "$STUBS"
REAL_CP="$(command -v cp)"
export REAL_CP

cat > "$STUBS/cp" <<'STUB'
#!/bin/sh
case "$1" in
  /boot/vmlinuz-*) printf 'kernel fixture\n' > "$2" ;;
  *) exec "$REAL_CP" "$@" ;;
esac
STUB

cat > "$STUBS/mount" <<'STUB'
#!/bin/sh
[ "$#" -eq 4 ] && [ "$1" = -o ] && [ "$2" = loop ] || exit 1
exec "$REAL_CP" -RP "$IMAGE_FIXTURE/." "$4/"
STUB

cat > "$STUBS/qemu-system-aarch64" <<'STUB'
#!/bin/sh
if [ "$#" -eq 1 ] && [ "$1" = --version ]; then
  printf 'QEMU fixture\n'
else
  cat "$SMOKE_FIXTURE"
  exit "${FIXTURE_QEMU_STATUS:-0}"
fi
STUB

cat > "$STUBS/timeout" <<'STUB'
#!/bin/sh
[ "$1" = 600 ] || exit 1
shift
exec "$@"
STUB

printf '#!/bin/sh\nprintf "0\\n"\n' > "$STUBS/id"
printf '#!/bin/sh\nexit 1\n' > "$STUBS/mountpoint"
cat > "$STUBS/umount" <<'STUB'
#!/bin/sh
for unit in lxc@android.service SWAP.swap.swap lxc-net.service android-mount.service; do
  mask="$1/etc/systemd/system/$unit"
  [ -L "$mask" ] && [ "$(readlink "$mask")" = /dev/null ] || exit 1
done
printf 'smoke-copy vendor masks verified\n'
STUB
printf '#!/bin/sh\nexit 0\n' > "$STUBS/sync"
chmod +x "$STUBS"/*
export PATH="$STUBS:$PATH"

GOOD="$TMP/good.log"
cat > "$GOOD" <<'EOF'
Welcome to OPOS
Started opos-linkd.service
Started opos-kiosk.service
Finished opos-state.service
opos-state: mounted
Reached target opos.target
OPOS-SMOKE unit=opos-kiosk ActiveState=active SubState=running NRestarts=0 Result=success
OPOS-SMOKE unit=opos-linkd ActiveState=active SubState=running NRestarts=0 Result=success
OPOS-SMOKE unit=opos-state ActiveState=active SubState=exited NRestarts=0 Result=success
OPOS-SMOKE failed_units=0
EOF

export IMAGE_FIXTURE="$TMP/image"
mkdir -p "$IMAGE_FIXTURE/usr/lib/systemd/system" "$IMAGE_FIXTURE/etc/systemd/system"
printf 'Requires=lxc@android.service\n' > "$IMAGE_FIXTURE/usr/lib/systemd/system/opos-kiosk.service"

prepare_out() {
  mkdir -p "$TMP/$1"
  printf 'image fixture\n' > "$TMP/$1/opos-rootfs.img"
}

failures=0
expect_run() {
  local name="$1" serial="$2" expected="$3" pattern="$4" status=0
  prepare_out "$name"
  SMOKE_FIXTURE="$serial" bash "$SMOKE" "$TMP/$name" > "$TMP/$name.result" 2>&1 || status=$?
  if [ "$status" -eq "$expected" ] && grep -Fq -- "$pattern" "$TMP/$name.result"; then
    printf 'PASS: %s (smoke exit %s, %s)\n' "$name" "$status" "$pattern"
  else
    printf 'FAIL: %s (smoke exit %s, expected %s with %s)\n' "$name" "$status" "$expected" "$pattern"
    cat "$TMP/$name.result"
    failures=$((failures + 1))
  fi
}

expect_run good "$GOOD" 0 'QEMU exited cleanly: PASS'
if grep -Fq 'smoke-copy vendor masks verified' "$TMP/good.result" &&
    [ "$(cat "$TMP/good/opos-rootfs.img")" = 'image fixture' ] &&
    [ -z "$(ls -A "$IMAGE_FIXTURE/etc/systemd/system")" ]; then
  printf 'PASS: vendor masks exist only in the smoke copy; source image and tree unchanged\n'
else
  printf 'FAIL: smoke masks missing or source image/tree changed\n'
  failures=$((failures + 1))
fi
if bash "$SMOKE" --evaluate-log "$GOOD" 0 > "$TMP/evaluate-only.result" 2>&1 &&
    grep -Fq 'opos-kiosk.service final state: PASS' "$TMP/evaluate-only.result"; then
  printf 'PASS: fixture can be evaluated without running the smoke setup\n'
else
  printf 'FAIL: evaluate-only mode did not pass the good fixture\n'
  cat "$TMP/evaluate-only.result"
  failures=$((failures + 1))
fi

sed '/unit=opos-kiosk /s/active SubState=running NRestarts=0 Result=success/failed SubState=failed NRestarts=0 Result=exit-code/' \
  "$GOOD" > "$TMP/kiosk-exit-75.log"
printf 'opos-kiosk.service: Main process exited, code=exited, status=75/TEMPFAIL\n' >> "$TMP/kiosk-exit-75.log"
expect_run kiosk-exit-75 "$TMP/kiosk-exit-75.log" 1 'opos-kiosk.service final state: FAIL'

sed '/unit=opos-linkd /s/active SubState=running NRestarts=0 Result=success/failed SubState=failed NRestarts=5 Result=start-limit-hit/' \
  "$GOOD" > "$TMP/link-start-limit.log"
expect_run link-start-limit "$TMP/link-start-limit.log" 1 'opos-linkd.service final state: FAIL'

sed 's/failed_units=0/failed_units=1/' "$GOOD" > "$TMP/unit-count.log"
expect_run unit-count "$TMP/unit-count.log" 1 'zero failed units: FAIL'

sed '/^OPOS-SMOKE/d' "$GOOD" > "$TMP/started-only.log"
expect_run started-only "$TMP/started-only.log" 1 'opos-kiosk.service final state: FAIL'

sed '/unit=opos-linkd /p' "$GOOD" > "$TMP/repeated.log"
expect_run repeated "$TMP/repeated.log" 1 'opos-linkd.service final state: FAIL'

sed '/unit=opos-state /s/Result=success/Result=success unexpected/' "$GOOD" > "$TMP/malformed.log"
expect_run malformed "$TMP/malformed.log" 1 'opos-state.service final state: FAIL'

sed '/unit=opos-kiosk /s/NRestarts=0/NRestarts=1/' "$GOOD" > "$TMP/restarted.log"
expect_run restarted "$TMP/restarted.log" 1 'opos-kiosk.service final state: FAIL'

cp "$GOOD" "$TMP/failed-result.log"
printf "systemd[1]: opos-linkd.service: Failed with result 'exit-code'.\n" >> "$TMP/failed-result.log"
expect_run failed-result "$TMP/failed-result.log" 1 'no OPOS unit failure: FAIL'

prepare_out output-symlinks
printf 'sentinel\n' > "$TMP/untouched"
for output in qemu-serial.log qemu-smoke.txt; do
  cp "$TMP/untouched" "$TMP/$output.sentinel"
  ln -s "$TMP/$output.sentinel" "$TMP/output-symlinks/$output"
done
expect_run output-symlinks "$GOOD" 0 'QEMU exited cleanly: PASS'
for output in qemu-serial.log qemu-smoke.txt; do
  if [ ! -L "$TMP/output-symlinks/$output" ] && cmp -s "$TMP/$output.sentinel" "$TMP/untouched"; then
    printf 'PASS: %s replaced the symlink and preserved its sentinel\n' "$output"
  else
    printf 'FAIL: %s followed a symlink outside OUTDIR\n' "$output"
    failures=$((failures + 1))
  fi
done

for unit in opos-kiosk.service opos-smoke-poweroff.service \
  lxc@android.service SWAP.swap.swap lxc-net.service android-mount.service; do
  cp "$TMP/untouched" "$TMP/$unit.sentinel"
  ln -s "$TMP/$unit.sentinel" "$IMAGE_FIXTURE/etc/systemd/system/$unit"
  expect_run "$unit-symlink" "$GOOD" 1 'unsafe smoke image file:'
  cmp -s "$TMP/$unit.sentinel" "$TMP/untouched" || {
    printf 'FAIL: %s sentinel was overwritten\n' "$unit"
    failures=$((failures + 1))
  }
  rm -- "$IMAGE_FIXTURE/etc/systemd/system/$unit"
  mkdir "$IMAGE_FIXTURE/etc/systemd/system/$unit"
  expect_run "$unit-directory" "$GOOD" 1 'unsafe smoke image file:'
  rmdir "$IMAGE_FIXTURE/etc/systemd/system/$unit"
done

mkdir -p "$TMP/outside-systemd/system"
cp "$TMP/untouched" "$TMP/outside-systemd/system/opos-kiosk.service"
rmdir "$IMAGE_FIXTURE/etc/systemd/system" "$IMAGE_FIXTURE/etc/systemd"
ln -s "$TMP/outside-systemd" "$IMAGE_FIXTURE/etc/systemd"
expect_run symlinked-parent "$GOOD" 1 'symlink in smoke image path: etc/systemd'
cmp -s "$TMP/outside-systemd/system/opos-kiosk.service" "$TMP/untouched" || {
  printf 'FAIL: symlinked parent let the image overwrite a sentinel\n'
  failures=$((failures + 1))
}

[ "$failures" -eq 0 ]
