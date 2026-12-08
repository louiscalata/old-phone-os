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
def record_for(name):
    data = (root / f"{name}.img").read_bytes()
    return ("purpose=persistent\ndebug_shell=disabled\n"
            f"boot_img_sha256={hashlib.sha256(data).hexdigest()}\nboot_img_bytes={len(data)}\n")


record = record_for("clean")
(root / "clean.record").write_text(record)
(root / "crc.record").write_text(record_for("crc"))
records = {
    "ram": record.replace("purpose=persistent", "purpose=ram-test"),
    "enabled": record.replace("debug_shell=disabled", "debug_shell=enabled-ram-test-only"),
    "garbage": record.replace("debug_shell=disabled", "debug_shell=garbage"),
    "forbidden": record + "persistent_install=forbidden\n",
    "wrong-hash": record.replace(hashlib.sha256((root / "clean.img").read_bytes()).hexdigest(), "0" * 64),
    "wrong-size": record.replace("boot_img_bytes=16384", "boot_img_bytes=16385"),
    "invalid-hash": record.replace("boot_img_sha256=", "boot_img_sha256=xyz"),
    "invalid-size": record.replace("boot_img_bytes=16384", "boot_img_bytes=+16384"),
    "malformed": record + "not a key/value line\n",
    "empty-value": record + "note=\n",
    "invalid-key": record + "bad key=value\n",
    "control": record + "note=bad\x00value\n",
    "duplicate-extra": record + "note=one\nnote=two\n",
    "incomplete": "purpose=persistent\ndebug_shell=disabled\n",
}
for key in ("purpose", "debug_shell", "boot_img_sha256", "boot_img_bytes"):
    lines = record.splitlines(keepends=True)
    records[f"missing-{key}"] = "".join(line for line in lines if not line.startswith(key + "="))
    records[f"duplicate-{key}"] = record + next(line for line in lines if line.startswith(key + "="))
for name, contents in records.items():
    (root / f"{name}.record").write_text(contents)
(root / "bad-encoding.record").write_bytes(record.encode() + b"note=\xff\n")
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
expect 2 'exactly one boot record' gate "$work/output.img" "$work/clean.record"
ln -s "$work/output.img" "$work/alias.img"
expect 2 'purpose=ram-test' gate "$work/alias.img"
# Even clean RAM-test output cannot be repackaged as persistent by default.
cp "$work/output.img.boot-record.txt" "$work/clean.img.boot-record.txt"
expect 2 'persistent image gate refused' package clean disabled
rm "$work/clean.img.boot-record.txt"

# Removing or renaming the clean RAM-test record never authorizes the image.
cp "$work/output.img.boot-record.txt" "$work/ram-original.record"
rm "$work/output.img.boot-record.txt"
expect 2 'boot record is required' gate "$work/output.img"
expect 0 'debug_shell=absent' gate --report "$work/output.img"
cp "$work/ram-original.record" "$work/output.img.boot-record.txt"
mv "$work/output.img.boot-record.txt" "$work/renamed.record"
expect 2 'boot record is required' gate "$work/output.img"
expect 2 'purpose=ram-test' gate "$work/output.img" "$work/renamed.record"
# A purpose-only edit still carries the RAM-test prohibition.
sed 's/purpose=ram-test/purpose=persistent/' "$work/ram-original.record" >"$work/output.img.boot-record.txt"
expect 2 'forbids persistent installation' gate "$work/output.img"
# Replacing the record with a short forged one or another image's record fails.
cp "$work/incomplete.record" "$work/output.img.boot-record.txt"
expect 2 'boot_img_sha256 is missing' gate "$work/output.img"
cp "$work/crc.record" "$work/output.img.boot-record.txt"
expect 2 'boot_img_sha256 mismatch' gate "$work/output.img"
rm "$work/output.img.boot-record.txt"

# Exactly one record identity: same path and aliases work, separate copies do not.
cp "$work/clean.record" "$work/clean.img.boot-record.txt"
expect 0 'verdict=allowed' gate "$work/clean.img"
expect 0 'verdict=allowed' gate "$work/clean.img" "$work/clean.img.boot-record.txt"
ln -s "$work/clean.img.boot-record.txt" "$work/record-alias"
expect 0 'verdict=allowed' gate "$work/clean.img" "$work/record-alias"
expect 2 'exactly one boot record' gate "$work/clean.img" "$work/clean.record"
expect 2 'boot record refused' gate "$work/clean.img" "$work/nonexistent.record"
expect 0 'debug_shell=absent' gate --report "$work/clean.img" "$work/ram.record"
rm "$work/clean.img.boot-record.txt"
expect 2 'boot record refused' gate "$work/clean.img" "$work/record-alias"
ln -s "$work/nonexistent.record" "$work/clean.img.boot-record.txt"
expect 2 'boot record refused' gate "$work/clean.img" "$work/clean.record"
rm "$work/clean.img.boot-record.txt"
# The hash binds bytes outside the ramdisk as well.
cp "$work/clean.img" "$work/modified.img"
printf 'x' >>"$work/modified.img"
expect 2 'boot_img_sha256 mismatch' gate "$work/modified.img" "$work/clean.record"

expect 0 'verdict=allowed' gate "$work/clean.img" "$work/clean.record"
expect 2 'boot record is required' gate "$work/clean.img"
expect 0 'debug_shell=absent' gate --report "$work/clean.img"
expect 0 'verdict=allowed' gate "$work/crc.img" "$work/crc.record"
for name in shell bash ash debug-env debug-marker symlink executable; do
    expect 2 'debug_shell=present' gate "$work/$name.img"
    expect 0 'debug_shell=present' gate --report "$work/$name.img"
done
expect 0 'debug_shell=absent' gate --report "$work/clean.img" "$work/clean.record"
for name in ram enabled garbage forbidden wrong-hash wrong-size invalid-hash invalid-size \
    malformed empty-value invalid-key control duplicate-extra incomplete bad-encoding \
    missing-purpose missing-debug_shell missing-boot_img_sha256 missing-boot_img_bytes \
    duplicate-purpose duplicate-debug_shell duplicate-boot_img_sha256 duplicate-boot_img_bytes; do
    expect 2 'boot record refused' gate "$work/clean.img" "$work/$name.record"
done
expect 2 'boot record refused' gate "$work/clean.img" "$work/nonexistent.record"
expect 2 'boot record refused' gate "$work/clean.img" "$work"

# Corrupt the newly written staged record immediately before enforcement.
# This must fail before any destination artifact is replaced or created.
mkdir "$work/boot-copy"
cp "$boot_dir/make-opos-boot.sh" "$boot_dir/boot-image.py" "$work/boot-copy/"
export OPOS_TEST_REAL_GATE="$boot_dir/check-persistent-image.sh"
export OPOS_TEST_STAGED_GATE="$work/staged-gate-called"
cat >"$work/boot-copy/check-persistent-image.sh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
if [ "$1" != --report ]; then
    [ "$#" -eq 2 ] && [ -f "$2" ]
    grep -qx 'purpose=persistent' "$2"
    printf 'boot_img_bytes=1\n' >>"$2"
    printf 'called\n' >>"$OPOS_TEST_STAGED_GATE"
fi
exec bash "$OPOS_TEST_REAL_GATE" "$@"
STUB
package_bad_record() {
    OPOS_BOOT_PINS="$work/clean.pins" OPOS_BOOT_SIGNOFF="$work/clean.disabled.signoff" \
        bash "$work/boot-copy/make-opos-boot.sh" "$work/clean.img" "$work/publication.img"
}
expect 1 'staged image and record' package_bad_record
[ -f "$OPOS_TEST_STAGED_GATE" ]
[ ! -e "$work/publication.img" ]
[ ! -e "$work/publication.img.sha256" ]
[ ! -e "$work/publication.img.boot-record.txt" ]
for suffix in '' .sha256 .boot-record.txt; do
    printf 'original %s\n' "$suffix" >"$work/publication.img$suffix"
    cp "$work/publication.img$suffix" "$work/before$suffix"
done
expect 1 'staged image and record' package_bad_record
for suffix in '' .sha256 .boot-record.txt; do
    cmp "$work/publication.img$suffix" "$work/before$suffix"
done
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
