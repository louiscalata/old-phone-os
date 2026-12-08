#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# EMULATION ONLY kernel: runner's own Ubuntu generic arm64 kernel is used for QEMU smoke testing.
# It is never shipped and has nothing to do with the Duo's vendor 4.14 kernel.

set -eu
set -o pipefail

usage() { printf 'Usage: %s OUTDIR | --evaluate-log SERIAL_LOG QEMU_EXIT_STATUS\n' "$0" >&2; exit 1; }
die() { printf 'qemu-smoke: %s\n' "$*" >&2; exit 1; }

check() {
  local desc="$1"; shift
  if "$@"; then
    printf '%s: PASS\n' "$desc"
  else
    printf '%s: FAIL\n' "$desc"
    return 1
  fi
}

evaluate_log() {
  local serial="$1" qemu_status="$2" failed=0
  check "Welcome to OPOS banner" grep -iqE 'Welcome to.*OPOS' "$serial" || failed=1
  check "Reached target opos.target" grep -qE 'Reached target (opos\.target|OPOS)' "$serial" || failed=1
  check "serial contains opos-state:" grep -q 'opos-state:' "$serial" || failed=1
  if ! awk '
    function report(label, ok) {
      print label ": " (ok ? "PASS" : "FAIL")
      if (!ok) fail = 1
    }
    { sub(/\r$/, "") }
    tolower($0) ~ /phosh/ { phosh = 1 }
    /^OPOS-SMOKE unit=opos-(kiosk|linkd|state)([[:space:]]|$)/ {
      unit = $2
      seen[unit]++
      if (unit == "unit=opos-state") {
        good[unit] = $0 ~ /^OPOS-SMOKE unit=opos-state ActiveState=active SubState=exited NRestarts=[0-9]+ Result=success$/
      } else {
        good[unit] = $0 ~ /^OPOS-SMOKE unit=opos-(kiosk|linkd) ActiveState=active SubState=running NRestarts=0 Result=success$/
      }
      next
    }
    /^OPOS-SMOKE failed_units=/ {
      counts++
      zero = ($0 == "OPOS-SMOKE failed_units=0")
      next
    }
    /OPOS-SMOKE/ { malformed = 1 }
    /Failed with result/ && /(^|[^[:alnum:]_-])opos[-.][^[:space:]:]+([[:space:]:]|$)/ {
      unit_failed = 1
    }
    END {
      report("no phosh line", !phosh)
      report("opos-kiosk.service final state", seen["unit=opos-kiosk"] == 1 && good["unit=opos-kiosk"])
      report("opos-linkd.service final state", seen["unit=opos-linkd"] == 1 && good["unit=opos-linkd"])
      report("opos-state.service final state", seen["unit=opos-state"] == 1 && good["unit=opos-state"])
      report("zero failed units", counts == 1 && zero)
      report("smoke output format", !malformed)
      report("no OPOS unit failure", !unit_failed)
      exit fail
    }
  ' "$serial"; then
    failed=1
  fi
  check "QEMU exited cleanly" test "$qemu_status" -eq 0 || failed=1
  return "$failed"
}

if [ "${1:-}" = --evaluate-log ]; then
  [ "$#" -eq 3 ] || usage
  evaluate_log "$2" "$3"
  exit
fi

[ $# -eq 1 ] || usage
[ "$(id -u)" -eq 0 ] || { echo "Must run as root to loop-mount the image" >&2; exit 1; }
OUTDIR="$1"
[ -d "$OUTDIR" ] || { echo "OUTDIR not found" >&2; exit 1; }
ROOTFS_IMG="$OUTDIR/opos-rootfs.img"
[ -f "$ROOTFS_IMG" ] || { echo "Missing $ROOTFS_IMG" >&2; exit 1; }

SERIAL_LOG="$OUTDIR/qemu-serial.log"
RESULT_TXT="$OUTDIR/qemu-smoke.txt"
for output in "$SERIAL_LOG" "$RESULT_TXT"; do
  [ ! -d "$output" ] || die "output name is a directory: $output"
done

SMOKE_TMP=$(mktemp -d)
# shellcheck disable=SC2329 # Invoked by the EXIT trap.
cleanup() {
  if [ -n "${MNT:-}" ] && mountpoint -q "$MNT"; then
    if ! umount "$MNT"; then
      echo "Warning: could not unmount $MNT; leaving $SMOKE_TMP in place" >&2
      return
    fi
  fi
  rm -rf -- "$SMOKE_TMP"
}
trap cleanup EXIT

KERNEL_SRC="/boot/vmlinuz-$(uname -r)"
KERNEL_DST="$SMOKE_TMP/vmlinuz"
cp "$KERNEL_SRC" "$KERNEL_DST"

IMG_COPY="$SMOKE_TMP/rootfs.img"
cp "$ROOTFS_IMG" "$IMG_COPY"

MNT="$SMOKE_TMP/mnt"
mkdir -p "$MNT"
mount -o loop "$IMG_COPY" "$MNT"

# Check each parent before using it so an image symlink cannot redirect writes.
for rel in etc etc/systemd etc/systemd/system etc/systemd/system/opos.target.wants; do
  dir="$MNT/$rel"
  [ ! -L "$dir" ] || die "symlink in smoke image path: $rel"
  mkdir -p -- "$dir"
done
ADMIN="$MNT/etc/systemd/system"
KIOSK_UNIT=opos-kiosk.service
SERVICE_FILE="$ADMIN/opos-smoke-poweroff.service"
REPORTER="$ADMIN/opos-smoke-check.sh"
for file in "$ADMIN/$KIOSK_UNIT" "$SERVICE_FILE" "$REPORTER" \
  "$ADMIN/lxc@android.service" "$ADMIN/SWAP.swap.swap" \
  "$ADMIN/lxc-net.service" "$ADMIN/android-mount.service"; do
  if [ -L "$file" ] || { [ -e "$file" ] && [ ! -f "$file" ]; }; then
    die "unsafe smoke image file: ${file#"$MNT/"}"
  fi
done

# Dependency directives cannot be removed with a systemd drop-in.
# Override the kiosk unit and mask vendor units on the smoke image copy only.
sed '/^Requires=lxc@android[.]service$/d' "$MNT/usr/lib/systemd/system/$KIOSK_UNIT" \
  > "$ADMIN/$KIOSK_UNIT"
for unit in lxc@android.service SWAP.swap.swap lxc-net.service android-mount.service; do
  rm -f -- "$ADMIN/$unit"
  ln -s /dev/null "$ADMIN/$unit"
done

cat > "$REPORTER" <<'EOF'
#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later

sleep 60
for unit in opos-kiosk opos-linkd opos-state; do
  if properties=$(systemctl show -p ActiveState -p SubState -p NRestarts -p Result "$unit.service"); then
    printf '%s\n' "$properties" | awk -F= -v unit="$unit" '
      { value[$1] = $2 }
      END {
        printf "OPOS-SMOKE unit=%s ActiveState=%s SubState=%s NRestarts=%s Result=%s\n",
          unit, value["ActiveState"], value["SubState"], value["NRestarts"], value["Result"]
      }'
  fi
done
if units=$(systemctl --failed --plain --no-legend --no-pager); then
  printf '%s\n' "$units" | awk 'NF { count++ } END { printf "OPOS-SMOKE failed_units=%d\n", count }'
fi
systemctl poweroff
EOF

cat > "$SERVICE_FILE" <<'EOF'
[Unit]
Description=OPOS smoke poweroff
After=opos.target
Wants=opos.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh /etc/systemd/system/opos-smoke-check.sh
StandardOutput=tty
TTYPath=/dev/ttyAMA0

[Install]
WantedBy=multi-user.target
EOF

want="$ADMIN/opos.target.wants/opos-smoke-poweroff.service"
rm -f -- "$want"
ln -s ../opos-smoke-poweroff.service "$want"

sync
umount "$MNT"

QEMU_BIN=$(command -v qemu-system-aarch64 || true)
if [ ! -x "$QEMU_BIN" ]; then echo "qemu-system-aarch64 not found" >&2; exit 1; fi

if [ -w /dev/kvm ]; then
  KVM_ARGS="-enable-kvm -cpu host"
else
  KVM_ARGS="-cpu max"
fi

CMDLINE="root=/dev/vda rw rootfstype=ext4 console=ttyAMA0 opos.smoke=1 systemd.journald.forward_to_console=1"

rm -f -- "$SERIAL_LOG"
QEMU_STATUS=0
# KVM_ARGS contains fixed flags that must be split into separate arguments.
# shellcheck disable=SC2086
timeout 600 "$QEMU_BIN" -M virt $KVM_ARGS -m 2048 -smp 2 -nographic -no-reboot \
  -kernel "$KERNEL_DST" -append "$CMDLINE" \
  -drive file="$IMG_COPY",if=virtio,format=raw \
  >"$SERIAL_LOG" 2>&1 || QEMU_STATUS=$?

QEMU_VER=$("$QEMU_BIN" --version | head -n1)
KERNEL_VER=$(uname -r)

rm -f -- "$RESULT_TXT"
RESULT=0
{
  echo "QEMU version: $QEMU_VER"
  echo "Kernel version: $KERNEL_VER"
  echo "QEMU exit status: $QEMU_STATUS"
  echo ""
  evaluate_log "$SERIAL_LOG" "$QEMU_STATUS" || RESULT=$?
  echo 'NOTE: opos-kiosk (#356) draws two layer-shell panels on phoc; the smoke check only proves the service stays running, not that panels are visible' || true
} > "$RESULT_TXT"
cat "$RESULT_TXT"
exit "$RESULT"
