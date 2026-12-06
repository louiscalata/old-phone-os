#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# EMULATION ONLY kernel: runner's own Ubuntu generic arm64 kernel is used for QEMU smoke testing.
# It is never shipped and has nothing to do with the Duo's vendor 4.14 kernel.

set -eu
set -o pipefail

usage() { echo "Usage: $0 OUTDIR" >&2; exit 1; }

[ $# -eq 1 ] || usage
[ "$(id -u)" -eq 0 ] || { echo "Must run as root to loop-mount the image" >&2; exit 1; }
OUTDIR="$1"
[ -d "$OUTDIR" ] || { echo "OUTDIR not found" >&2; exit 1; }
ROOTFS_IMG="$OUTDIR/opos-rootfs.img"
[ -f "$ROOTFS_IMG" ] || { echo "Missing $ROOTFS_IMG" >&2; exit 1; }

SERIAL_LOG="$OUTDIR/qemu-serial.log"
RESULT_TXT="$OUTDIR/qemu-smoke.txt"
TMPDIR=$(mktemp -d)
cleanup() {
  if [ -n "${MNT:-}" ] && mountpoint -q "$MNT"; then
    if ! umount "$MNT"; then
      echo "Warning: could not unmount $MNT; leaving $TMPDIR in place" >&2
      return
    fi
  fi
  rm -rf -- "$TMPDIR"
}
trap cleanup EXIT

KERNEL_SRC="/boot/vmlinuz-$(uname -r)"
KERNEL_DST="$TMPDIR/vmlinuz"
cp "$KERNEL_SRC" "$KERNEL_DST"

IMG_COPY="$TMPDIR/rootfs.img"
cp "$ROOTFS_IMG" "$IMG_COPY"

MNT="$TMPDIR/mnt"
mkdir -p "$MNT"
mount -o loop "$IMG_COPY" "$MNT"

# Dependency directives cannot be removed with a systemd drop-in.
# Override the kiosk unit and mask the vendor bridge on the smoke image copy.
KIOSK_UNIT=opos-kiosk.service
sed '/^Requires=lxc@android[.]service$/d' "$MNT/usr/lib/systemd/system/$KIOSK_UNIT" \
  > "$MNT/etc/systemd/system/$KIOSK_UNIT"
ln -sfn /dev/null "$MNT/etc/systemd/system/lxc@android.service"

SERVICE_FILE="$MNT/etc/systemd/system/opos-smoke-poweroff.service"
cat > "$SERVICE_FILE" <<'EOF'
[Unit]
Description=OPOS smoke poweroff
After=opos.target
Wants=opos.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh -c 'systemctl --failed --no-legend; systemctl status opos-kiosk opos-link --no-pager; sleep 60; systemctl poweroff'

[Install]
WantedBy=multi-user.target
EOF

mkdir -p "$MNT/etc/systemd/system/opos.target.wants"
ln -sf ../opos-smoke-poweroff.service "$MNT/etc/systemd/system/opos.target.wants/opos-smoke-poweroff.service"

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

: > "$SERIAL_LOG"
QEMU_STATUS=0
# KVM_ARGS contains fixed flags that must be split into separate arguments.
# shellcheck disable=SC2086
timeout 600 "$QEMU_BIN" -M virt $KVM_ARGS -m 2048 -smp 2 -nographic -no-reboot \
  -kernel "$KERNEL_DST" -append "$CMDLINE" \
  -drive file="$IMG_COPY",if=virtio,format=raw \
  >"$SERIAL_LOG" 2>&1 || QEMU_STATUS=$?

QEMU_VER=$("$QEMU_BIN" --version | head -n1)
KERNEL_VER=$(uname -r)

{
  echo "QEMU version: $QEMU_VER"
  echo "Kernel version: $KERNEL_VER"
  echo "QEMU exit status: $QEMU_STATUS"
  echo ""
} > "$RESULT_TXT"

check() {
  local desc="$1"; shift
  if "$@"; then echo "$desc: PASS" >> "$RESULT_TXT"; else echo "$desc: FAIL" >> "$RESULT_TXT"; fi
}

# Criteria from serial log
check "Welcome to OPOS banner" grep -iqE 'Welcome to.*OPOS' "$SERIAL_LOG"
check "Reached target opos.target" grep -qE 'Reached target (opos\.target|OPOS)' "$SERIAL_LOG"
# shellcheck disable=SC2016 # The child Bash expands its positional argument.
{
  check "opos-link.service started" bash -c 'grep -iE "opos-link\.service" "$1" | grep -iq "started"' _ "$SERIAL_LOG"
  check "opos-kiosk.service started" bash -c 'grep -iE "opos-kiosk\.service" "$1" | grep -iq "started"' _ "$SERIAL_LOG"
  check "no phosh line" bash -c '! grep -iq "phosh" "$1"' _ "$SERIAL_LOG"
  check "opos-state.service finished" bash -c 'grep -iE "opos-state\.service" "$1" | grep -iqE "finished|active|running"' _ "$SERIAL_LOG"
}
check "serial contains opos-state:" grep -q 'opos-state:' "$SERIAL_LOG"

check "QEMU exited cleanly" test "$QEMU_STATUS" -eq 0
cat "$RESULT_TXT"
if grep -q ': FAIL$' "$RESULT_TXT"; then exit 1; fi
