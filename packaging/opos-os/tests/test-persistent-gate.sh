#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
boot_dir=$script_dir/../boot
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
unset OPOS_BOOT_PINS OPOS_BOOT_SIGNOFF

python3 -I - "$work" <<'PY'
import gzip
import hashlib
from pathlib import Path
import stat
import struct
import sys

root = Path(sys.argv[1])
page = 4096


def entry(name, data=b"", mode=stat.S_IFREG | 0o755, crc=False):
    name = name.encode() + b"\0"
    fields = [1, mode, 0, 0, 1, 0, len(data), 0, 0, 0, 0, len(name),
              sum(data) & 0xffffffff if crc else 0]
    result = (b"070702" if crc else b"070701") + b"".join(f"{v:08x}".encode() for v in fields) + name
    result += b"\0" * (-len(result) % 4)
    result += data
    return result + b"\0" * (-len(result) % 4)


trailer = entry("TRAILER!!!", mode=0)
clean = entry("init", b"#!/bin/sh\necho ready\n") + trailer


def image(ramdisk):
    pages = (len(ramdisk) + page - 1) // page
    data = bytearray((3 + pages) * page)
    data[:8] = b"ANDROID!"
    struct.pack_into("<10I", data, 8, 1, 0, len(ramdisk), 0, 0, 0, 0, page, 2, 1)
    cmdline = b"androidboot.hardware=surfaceduo datapart=/dev/sda6"
    data[64:64 + len(cmdline)] = cmdline
    struct.pack_into("<IQIIQ", data, 1632, 0, 0, 1660, 40, 0)
    data[page] = 1
    data[2 * page:2 * page + len(ramdisk)] = ramdisk
    struct.pack_into(">10I", data, (2 + pages) * page, 0xd00dfeed, 40, 40, 40, 40, 17, 16, 0, 0, 0)
    return data


def fixture(name, data):
    (root / f"{name}.img").write_bytes(data)
    sha = hashlib.sha256(data).hexdigest()
    (root / f"{name}.pins").write_text(f"A_SHA256={sha}\nA_BYTES={len(data)}\n")
    for value in ("disabled", "enabled-ram-test-only", "garbage"):
        (root / f"{name}.{value}.signoff").write_text(
            f"IMAGE_SHA256={sha}\nROOTFS_SHA256={'1' * 64}\nMODULES_SHA256={'2' * 64}\n"
            f"ROOTFS_MODULES_MATCH=verified\nINITRAMFS_DEBUG_SHELL={value}\n")


fixture("clean", image(gzip.compress(clean, mtime=0)))
for name, payload in {
    "shell": b"#!/bin/sh\nbusybox telnetd -l /bin/sh\n",
    "bash": b"telnetd -l /bin/bash",
    "ash": b"telnetd -l '/bin/ash'",
    "debug-env": b"if [ -n \"$DEBUG_SHELL\" ]; then\n busybox telnetd; fi",
    "debug-marker": b"# debug-shell\ntelnetd &",
}.items():
    fixture(name, image(gzip.compress(entry("init", payload) + trailer, mtime=0)))
fixture("symlink", image(gzip.compress(entry("usr/sbin/telnetd", b"/bin/busybox", stat.S_IFLNK | 0o777) + trailer)))
fixture("executable", image(gzip.compress(entry("sbin/telnetd", b"binary") + trailer)))
fixture("crc", image(gzip.compress(entry("init", b"#!/bin/sh\necho ready\n", crc=True) + trailer)))
fixture("compression", image(b"uncompressed"))
fixture("bad-cpio", image(gzip.compress(b"not newc")))
fixture("missing-trailer", image(gzip.compress(entry("init", b"#!/bin/sh"))))
fixture("trailing-data", image(gzip.compress(clean + b"another archive")))
fixture("truncated-gzip", image(gzip.compress(clean)[:-5]))
fixture("truncated-name", image(gzip.compress(entry("init")[:112])))
fixture("truncated-payload", image(gzip.compress(entry("init", b"12345678")[:-4])))
bad_checksum = bytearray(entry("init", b"ready", crc=True))
bad_checksum[102:110] = b"00000000"
fixture("bad-checksum", image(gzip.compress(bad_checksum + trailer)))
base = image(gzip.compress(clean))
for name, offset, fmt, value in (
    ("bad-version", 40, "<I", 3), ("bad-page", 36, "<I", 2048),
    ("bad-header-size", 1644, "<I", 1661), ("empty-kernel", 8, "<I", 0),
    ("empty-ramdisk", 16, "<I", 0), ("zero-os", 44, "<I", 0),
    ("bad-dtb", 3 * page, ">I", 0), ("dtb-bounds", 1648, "<I", len(base)),
    ("bad-recovery", 1632, "<I", 1),
):
    changed = bytearray(base)
    struct.pack_into(fmt, changed, offset, value)
    fixture(name, changed)
changed = bytearray(base)
changed[64:576] = b"\0" * 512
fixture("no-cmdline", changed)
(root / "truncated.img").write_bytes(base[:100])
with (root / "oversize.img").open("wb") as stream:
    stream.write(base)
    stream.truncate(100663297)
(root / "clean.record").write_text("purpose=persistent\ndebug_shell=disabled\n")
(root / "ram.record").write_text("purpose=ram-test\ndebug_shell=disabled\n")
(root / "enabled.record").write_text("purpose=persistent\ndebug_shell=enabled-ram-test-only\n")
(root / "garbage.record").write_text("purpose=persistent\ndebug_shell=garbage\n")
(root / "missing.record").write_text("purpose=persistent\n")
(root / "duplicate.record").write_text("purpose=persistent\ndebug_shell=disabled\ndebug_shell=disabled\n")
(root / "forbidden.record").write_text("purpose=persistent\ndebug_shell=disabled\npersistent_install=forbidden\n")
PY

checks=0
expect() {
    local expected=$1 text=$2 status=0 message
    shift 2
    message=$("$@" 2>&1) || status=$?
    if [ "$status" -ne "$expected" ] || [[ $message != *"$text"* ]]; then
        printf 'Expected exit %s containing %s; got %s: %s\n' "$expected" "$text" "$status" "$message" >&2
        exit 1
    fi
    checks=$((checks + 1))
}

package() {
    local fixture=$1 signoff=$2
    shift 2
    OPOS_BOOT_PINS="$work/$fixture.pins" OPOS_BOOT_SIGNOFF="$work/$fixture.$signoff.signoff" \
        bash "$boot_dir/make-opos-boot.sh" "$@" "$work/$fixture.img" "$work/output.img"
}

gate() { bash "$boot_dir/check-persistent-image.sh" "$@"; }

expect 0 'staged output.img' package clean disabled --purpose persistent
grep -qx 'purpose=persistent' "$work/output.img.boot-record.txt"
grep -qx 'debug_shell=disabled' "$work/output.img.boot-record.txt"
expect 0 'verdict=allowed' gate "$work/output.img"
expect 2 'needs disabled sign-off' package clean enabled-ram-test-only --purpose persistent
expect 0 'staged output.img' package shell enabled-ram-test-only --purpose ram-test
grep -qx 'purpose=ram-test' "$work/output.img.boot-record.txt"
grep -qx 'debug_shell=enabled-ram-test-only' "$work/output.img.boot-record.txt"
grep -qx 'persistent_install=forbidden' "$work/output.img.boot-record.txt"
expect 2 'purpose=ram-test' gate "$work/output.img"
expect 2 'ram-test debug shell policy' package clean garbage --purpose ram-test
expect 2 'needs disabled sign-off' package clean garbage
expect 2 'persistent image gate refused' package shell disabled
expect 0 'staged output.img' package clean disabled --purpose ram-test
expect 2 'purpose=ram-test' gate "$work/output.img" "$work/clean.record"
ln -s "$work/output.img" "$work/alias.img"
expect 2 'purpose=ram-test' gate "$work/alias.img"
# Even clean RAM-test output cannot be repackaged as persistent by default.
cp "$work/output.img.boot-record.txt" "$work/clean.img.boot-record.txt"
expect 2 'persistent image gate refused' package clean disabled
rm "$work/clean.img.boot-record.txt"

expect 0 'verdict=allowed' gate "$work/clean.img" "$work/clean.record"
expect 0 'boot_img_bytes=16384' gate "$work/clean.img"
expect 0 'verdict=allowed' gate "$work/crc.img"
for name in shell bash ash debug-env debug-marker symlink executable; do
    expect 2 'debug_shell=present' gate "$work/$name.img"
    expect 0 'debug_shell=present' gate --report "$work/$name.img"
done
expect 0 'debug_shell=absent' gate --report "$work/clean.img" "$work/clean.record"
for name in ram enabled garbage missing duplicate forbidden; do
    expect 2 'boot record refused' gate "$work/clean.img" "$work/$name.record"
done
expect 2 'boot record refused' gate "$work/clean.img" "$work/nonexistent.record"
expect 2 'boot record refused' gate "$work/clean.img" "$work"
for name in truncated oversize compression bad-cpio missing-trailer trailing-data truncated-gzip \
    truncated-name truncated-payload bad-checksum bad-version bad-page bad-header-size \
    empty-kernel empty-ramdisk zero-os bad-dtb dtb-bounds bad-recovery no-cmdline nonexistent; do
    expect 2 'debug_shell=unknown' gate "$work/$name.img"
    expect 0 'verdict=forbidden' gate --report "$work/$name.img"
done
expect 2 'boot_img_bytes=100663297' gate "$work/oversize.img"
expect 0 'debug_shell=unknown' gate --report
expect 2 'usage:' gate
printf 'persistent gate: %s checks passed\n' "$checks"
