#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
cd -- "$SCRIPT_DIR/../../.."

LOCK="packaging/opos-os/kernel/kernel.lock"
BUILD_KERNEL="packaging/opos-os/kernel/build-kernel.sh"
MAKE_BOOT="packaging/opos-os/boot/make-opos-boot.sh"

if [ ! -f "$LOCK" ]; then
  echo "kernel.lock missing" >&2
  exit 1
fi

required_keys=(
  KERNEL_REPO
  KERNEL_COMMIT
  PORT_REPO
  PORT_COMMIT
  FRAGMENTS_REPO
  FRAGMENTS_BRANCH
  FRAGMENTS_COMMIT
  BUILD_IMAGE
  KERNEL_PATCHES
)

for k in "${required_keys[@]}"; do
  if ! grep -q "^${k}=" "$LOCK"; then
    echo "Missing key ${k} in kernel.lock" >&2
    exit 1
  fi
done

commit_keys=(KERNEL_COMMIT PORT_COMMIT FRAGMENTS_COMMIT)
for k in "${commit_keys[@]}"; do
  val=$(grep "^${k}=" "$LOCK" | cut -d= -f2-)
  if ! [[ "$val" =~ ^[0-9a-f]{40}$ ]]; then
    echo "Bad commit for ${k}: $val" >&2
    exit 1
  fi
done

build_image=$(grep "^BUILD_IMAGE=" "$LOCK" | cut -d= -f2-)
if ! [[ "$build_image" =~ @sha256:[0-9a-f]{64}$ ]]; then
  echo "BUILD_IMAGE missing sha256 digest: $build_image" >&2
  exit 1
fi

for f in "$BUILD_KERNEL" "$MAKE_BOOT"; do
  if [ ! -f "$f" ]; then
    echo "Missing script $f" >&2
    exit 1
  fi
  if grep -qE '^[[:space:]]*(exec[[:space:]]+)?(fastboot|adb|dd)([[:space:]]|$)' "$f"; then
    echo "Forbidden invocation found in $f" >&2
    exit 1
  fi
done

tmp=$(mktemp -d)
export OPOS_TEST_DEVICE_CALLS="$tmp/device-calls"

# Check the call log even when a script exits early, then remove the fixture.
cleanup() {
  local status=$?
  if [ -e "$OPOS_TEST_DEVICE_CALLS" ]; then
    echo "Forbidden device tool invocation:" >&2
    cat "$OPOS_TEST_DEVICE_CALLS" >&2
    status=1
  fi
  rm -rf -- "$tmp"
  exit "$status"
}
trap cleanup EXIT
unset OPOS_BOOT_PINS OPOS_BOOT_SIGNOFF
export TMPDIR="$tmp/work"
mkdir "$tmp/bin"
cat >"$tmp/bin/git" <<'GIT_STUB'
#!/usr/bin/env bash
touch "$OPOS_TEST_GIT_CALLED"
exit 99
GIT_STUB
cat >"$tmp/bin/fastboot" <<'DEVICE_STUB'
#!/usr/bin/env bash
printf '%s\n' "${0##*/}" >>"$OPOS_TEST_DEVICE_CALLS"
exit 99
DEVICE_STUB
cp "$tmp/bin/fastboot" "$tmp/bin/adb"
cp "$tmp/bin/fastboot" "$tmp/bin/dd"
chmod +x "$tmp/bin/git" "$tmp/bin/fastboot" "$tmp/bin/adb" "$tmp/bin/dd"
export OPOS_TEST_GIT_CALLED="$tmp/git-called"
export PATH="$tmp/bin:$PATH"

expect_refusal() {
  local reason=$1 message status
  shift
  status=0
  message=$(bash "$MAKE_BOOT" "$@" 2>&1) || status=$?
  if [ "$status" -ne 2 ] || [[ $message != *"$reason"* ]]; then
    printf 'Expected exit 2 mentioning %s, got %s (%s)\n' "$reason" "$status" "$message" >&2
    exit 1
  fi
  if [ -e "$TMPDIR" ] || [ -e "$tmp/publish" ] || [ -e "$OPOS_TEST_GIT_CALLED" ]; then
    echo "Refusal attempted a fetch or created a work or output directory" >&2
    exit 1
  fi
}

output=$tmp/publish/boot.img
expect_refusal 'expected INPUT'
expect_refusal 'missing value for --purpose' --purpose
expect_refusal 'missing value for --purpose' --purpose ''
expect_refusal 'unknown purpose' --purpose invalid "$tmp/input.img" "$output"
expect_refusal 'unknown route' --route D "$tmp/input.img" "$output"
expect_refusal 'local prebuilt boot image is missing' "$tmp/input.img" "$output"
printf 'A_SHA256=UNSET\n' >"$tmp/unset.pins"
OPOS_BOOT_PINS="$tmp/unset.pins" expect_refusal 'A_SHA256 is empty or UNSET' "$tmp/input.img" "$output"
route_unavailable='route unavailable pending verified local build inputs'
expect_refusal "$route_unavailable" --route B "$tmp" "$output"
expect_refusal "$route_unavailable" --route C "$tmp" "$output"

python3 -I - "$tmp" <<'PY'
import gzip
import hashlib
from pathlib import Path
import struct
import sys

root = Path(sys.argv[1])
page = 4096
name = b"TRAILER!!!\0"
fields = [0] * 13
fields[11] = len(name)
archive = b"070701" + b"".join(f"{value:08x}".encode() for value in fields) + name
archive += b"\0" * (-len(archive) % 4)
ramdisk = gzip.compress(archive, mtime=0)
image = bytearray(4 * page)
image[:8] = b"ANDROID!"
struct.pack_into("<10I", image, 8, 1, 0, len(ramdisk), 0, 0, 0, 0, page, 2, 1)
cmdline = b"androidboot.hardware=surfaceduo datapart=/dev/sda6"
image[64:64 + len(cmdline)] = cmdline
struct.pack_into("<IQIIQ", image, 1632, 0, 0, 1660, 40, 0)
image[page] = 1
image[2 * page:2 * page + len(ramdisk)] = ramdisk
struct.pack_into(">10I", image, 3 * page, 0xd00dfeed, 40, 40, 40, 40, 17, 16, 0, 0, 0)
def write_fixture(name, data):
    sha = hashlib.sha256(data).hexdigest()
    (root / f"{name}.img").write_bytes(data)
    (root / f"{name}.pins").write_text(f"A_SHA256={sha}\nA_BYTES={len(data)}\n")
    return sha

empty_ramdisk = bytearray(image)
struct.pack_into("<I", empty_ramdisk, 16, 0)
empty_ramdisk[2 * page:3 * page] = image[3 * page:4 * page]
write_fixture("empty-ramdisk", empty_ramdisk)

bad_fdt = bytearray(image)
struct.pack_into(">I", bad_fdt, 3 * page + 4, 41)
write_fixture("bad-fdt", bad_fdt)

missing_token = bytearray(image)
missing_token[64:64 + len(cmdline)] = b"androidboot.hardware=surfaceduo".ljust(len(cmdline), b"\0")
missing_token_sha = write_fixture("missing-token", missing_token)

sha = write_fixture("input", image)
(root / "wrong-bytes.pins").write_text(f"A_SHA256={sha}\nA_BYTES={len(image) + 1}\n")
wrong_sha = "0" * 64
(root / "wrong-sha.pins").write_text(f"A_SHA256={wrong_sha}\nA_BYTES={len(image)}\n")
signoff = (
    f"IMAGE_SHA256={sha}\nROOTFS_SHA256={'1' * 64}\nMODULES_SHA256={'2' * 64}\n"
    "ROOTFS_MODULES_MATCH=verified\nINITRAMFS_DEBUG_SHELL=disabled\n"
)
(root / "fixture.signoff").write_text(signoff)
(root / "wrong-sha.signoff").write_text(signoff.replace(f"IMAGE_SHA256={sha}", f"IMAGE_SHA256={wrong_sha}"))
(root / "unverified-modules.signoff").write_text(signoff.replace("ROOTFS_MODULES_MATCH=verified", "ROOTFS_MODULES_MATCH=unverified"))
(root / "enabled-debug.signoff").write_text(signoff.replace("INITRAMFS_DEBUG_SHELL=disabled", "INITRAMFS_DEBUG_SHELL=enabled"))
(root / "missing-token.signoff").write_text(signoff.replace(f"IMAGE_SHA256={sha}", f"IMAGE_SHA256={missing_token_sha}"))
PY

OPOS_BOOT_PINS="$tmp/empty-ramdisk.pins" expect_refusal 'ramdisk size out of range' "$tmp/empty-ramdisk.img" "$output"
OPOS_BOOT_PINS="$tmp/bad-fdt.pins" expect_refusal 'invalid FDT header' "$tmp/bad-fdt.img" "$output"
OPOS_BOOT_PINS="$tmp/input.pins" expect_refusal 'missing metadata for IMAGE_SHA256' "$tmp/input.img" "$output"
OPOS_BOOT_PINS="$tmp/wrong-bytes.pins" OPOS_BOOT_SIGNOFF="$tmp/fixture.signoff" \
  expect_refusal 'A_BYTES mismatch' "$tmp/input.img" "$output"
OPOS_BOOT_PINS="$tmp/wrong-sha.pins" OPOS_BOOT_SIGNOFF="$tmp/wrong-sha.signoff" \
  expect_refusal 'A_SHA256 SHA-256 mismatch' "$tmp/input.img" "$output"
OPOS_BOOT_PINS="$tmp/input.pins" OPOS_BOOT_SIGNOFF="$tmp/wrong-sha.signoff" \
  expect_refusal 'sign-off IMAGE_SHA256 mismatch' "$tmp/input.img" "$output"
OPOS_BOOT_PINS="$tmp/input.pins" OPOS_BOOT_SIGNOFF="$tmp/unverified-modules.signoff" \
  expect_refusal 'matching rootfs and kernel modules need verified sign-off' "$tmp/input.img" "$output"
OPOS_BOOT_PINS="$tmp/input.pins" OPOS_BOOT_SIGNOFF="$tmp/enabled-debug.signoff" \
  expect_refusal 'initramfs debug shell policy needs disabled sign-off' "$tmp/input.img" "$output"
OPOS_BOOT_PINS="$tmp/missing-token.pins" OPOS_BOOT_SIGNOFF="$tmp/missing-token.signoff" \
  expect_refusal 'missing main cmdline token datapart=/dev/sda6' "$tmp/missing-token.img" "$output"

ln "$tmp/input.img" "$tmp/alias.img"
OPOS_BOOT_PINS="$tmp/input.pins" OPOS_BOOT_SIGNOFF="$tmp/fixture.signoff" \
  expect_refusal 'aliases an input' "$tmp/input.img" "$tmp/alias.img"
[ "$tmp/input.img" -ef "$tmp/alias.img" ]
[ ! -e "$tmp/alias.img.sha256" ]
[ ! -e "$tmp/alias.img.boot-record.txt" ]

OPOS_BOOT_PINS="$tmp/input.pins" OPOS_BOOT_SIGNOFF="$tmp/fixture.signoff" \
  bash "$MAKE_BOOT" --route A "$tmp/input.img" "$output"
cmp "$tmp/input.img" "$output"
expected_hash=$(sed -n 's/^A_SHA256=//p' "$tmp/input.pins")
[ "$(cat "$output.sha256")" = "$expected_hash  boot.img" ]
grep -qx 'purpose=persistent' "$output.boot-record.txt"
grep -qx 'debug_shell=disabled' "$output.boot-record.txt"
grep -qx 'route=A' "$output.boot-record.txt"
grep -qx 'flashed=no' "$output.boot-record.txt"
[ ! -e "$OPOS_TEST_GIT_CALLED" ]
