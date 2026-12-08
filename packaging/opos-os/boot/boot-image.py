# SPDX-License-Identifier: GPL-3.0-or-later
"""Shared Android v2 validation and fail-closed persistent-image inspection."""

import gzip
import hashlib
import io
import os
import re
import stat
import struct
import sys
import zlib
from pathlib import Path

MAX_IMAGE = 100663296
MAX_ARCHIVE = 128 * 1024 * 1024


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def validate_boot(image):
    """Keep the packaging header checks common to both entry points."""
    size = os.fstat(image.fileno()).st_size
    header = image.read(1660)
    require(header[:8] == b"ANDROID!", "bad Android magic")
    require(len(header) == 1660, "truncated v2 header")
    kernel, _, ramdisk, _, second, _, _, page, version, os_version = struct.unpack_from("<10I", header, 8)
    require(version == 2, "header version must be 2")
    require(page == 4096, "page size must be 4096")
    require(kernel > 0, "kernel is empty")
    require(0 < ramdisk < 41943040, "ramdisk size out of range")
    recovery_size, recovery_offset, header_size, dtb_size = struct.unpack_from("<IQII", header, 1632)
    require(header_size == 1660, "bad v2 header size")

    def padded(length):
        return (length + page - 1) // page * page

    ramdisk_offset = page + padded(kernel)
    offset = ramdisk_offset + padded(ramdisk) + padded(second)
    if recovery_size:
        require(recovery_offset == offset, "bad recovery DTBO offset")
    offset += padded(recovery_size)
    require(offset + dtb_size <= size, "invalid DTB bounds")
    image.seek(offset)
    fdt = image.read(min(40, dtb_size))
    require(
        len(fdt) == 40 and fdt[:4] == b"\xd0\x0d\xfe\xed" and 40 <= struct.unpack_from(">I", fdt, 4)[0] <= dtb_size,
        "invalid FDT header",
    )
    require(os_version != 0, "OS version is zero")
    cmdline = header[64:576].split(b"\0", 1)[0].split()
    for token in (b"androidboot.hardware=surfaceduo", b"datapart=/dev/sda6"):
        require(token in cmdline, "missing main cmdline token " + token.decode())
    require(size <= MAX_IMAGE, f"image size {size} exceeds {MAX_IMAGE} bytes")
    return ramdisk_offset, ramdisk


def has_debug_shell(archive):
    """Parse every newc entry; reject unsupported/truncated/concatenated archives."""
    offset = 0
    found = False

    def aligned(end):
        padded = (end + 3) // 4 * 4
        require(padded <= len(archive), "truncated cpio padding")
        require(not any(archive[end:padded]), "invalid cpio padding")
        return padded

    while True:
        header = archive[offset : offset + 110]
        require(len(header) == 110, "truncated cpio header or missing trailer")
        require(header[:6] in (b"070701", b"070702"), "unsupported cpio format")
        require(re.fullmatch(b"[0-9a-fA-F]{104}", header[6:]) is not None, "invalid cpio header fields")
        fields = [int(header[i : i + 8], 16) for i in range(6, 110, 8)]
        mode, length, namesize, checksum = fields[1], fields[6], fields[11], fields[12]
        require(namesize > 1, "invalid cpio name size")
        start = offset + 110
        end = start + namesize
        require(end <= len(archive), "truncated cpio name")
        name = archive[start:end]
        require(name[-1:] == b"\0" and b"\0" not in name[:-1], "invalid cpio name")
        name = name[:-1]
        start = aligned(end)
        end = start + length
        require(end <= len(archive), "truncated cpio payload")
        payload = archive[start:end]
        offset = aligned(end)
        if header[:6] == b"070702":
            require(sum(payload) & 0xFFFFFFFF == checksum, "invalid cpio checksum")
        else:
            require(checksum == 0, "invalid newc checksum")
        if name == b"TRAILER!!!":
            require(length == 0, "invalid cpio trailer")
            require(not any(archive[offset:]), "unparsed data after cpio trailer")
            return found
        if name.rsplit(b"/", 1)[-1] == b"telnetd" and (stat.S_ISLNK(mode) or (stat.S_ISREG(mode) and mode & 0o111)):
            found = True
        # A telnetd reference itself qualifies a regular file for inspection.
        if stat.S_ISREG(mode) and b"telnetd" in payload:
            launch = re.search(rb"(?<![\w-])-l\s*[\"']?/bin/(?:sh|bash|ash)\b", payload)
            marker = re.search(rb"\b(?:DEBUG_SHELL|debug-shell)\b[\s\S]*\btelnetd\b", payload)
            if launch or marker:
                found = True


def inspect_ramdisk(image, offset, length):
    image.seek(offset)
    compressed = image.read(length)
    require(len(compressed) == length, "truncated ramdisk")
    require(compressed[:2] == b"\x1f\x8b", "unsupported ramdisk compression (expected gzip)")
    with gzip.GzipFile(fileobj=io.BytesIO(compressed)) as stream:
        archive = stream.read(MAX_ARCHIVE + 1)
    require(len(archive) <= MAX_ARCHIVE, "expanded ramdisk exceeds inspection limit")
    return has_debug_shell(archive)


def select_record(filename, explicit=None):
    """Resolve one record, rejecting missing arguments and conflicting sidecars."""
    records = [explicit] if explicit is not None else []
    for adjacent in (filename + ".boot-record.txt", os.path.realpath(filename) + ".boot-record.txt"):
        if os.path.lexists(adjacent) and adjacent not in records:
            records.append(adjacent)
    require(records, "boot record is required")
    for path in records:
        require(Path(path).is_file(), "boot record is not a readable regular file")
    require(
        all(os.path.samefile(records[0], path) for path in records[1:]),
        "expected exactly one boot record; supplied and adjacent records differ",
    )
    return records[0]


def check_record(path, image_hash, image_size):
    require(Path(path).is_file(), "boot record is not a readable regular file")
    values = {}
    for line in Path(path).read_text(encoding="utf-8").splitlines():
        key, sep, value = line.partition("=")
        require(
            sep
            and re.fullmatch(r"[a-z][a-z0-9_]*", key)
            and value
            and all(ord(char) >= 32 and ord(char) != 127 for char in value),
            "unparseable boot record line",
        )
        require(key not in values, f"duplicate {key} in boot record")
        values[key] = value
    require(values.get("purpose") != "ram-test", "boot record purpose=ram-test forbids persistent installation")
    require(values.get("purpose") == "persistent", "boot record purpose is missing or invalid")
    require(values.get("debug_shell") == "disabled", "boot record debug_shell must be disabled")
    require(values.get("persistent_install") != "forbidden", "boot record forbids persistent installation")
    require(
        re.fullmatch(r"[0-9a-f]{64}", values.get("boot_img_sha256", "")),
        "boot record boot_img_sha256 is missing or invalid",
    )
    require(values["boot_img_sha256"] == image_hash, "boot record boot_img_sha256 mismatch")
    require(
        re.fullmatch(r"[1-9][0-9]*", values.get("boot_img_bytes", "")),
        "boot record boot_img_bytes is missing or invalid",
    )
    require(values["boot_img_bytes"] == str(image_size), "boot record boot_img_bytes mismatch")


def gate(args):
    report = "--report" in args
    if report:
        args = [arg for arg in args if arg != "--report"]
    debug_shell = "unknown"
    size = "unknown"
    reasons = []
    if not 1 <= len(args) <= 2 or any(arg.startswith("--") for arg in args):
        reasons.append("usage: check-persistent-image.sh [--report] BOOT_IMG [BOOT_RECORD]")
    else:
        filename = args[0]
        try:
            size = os.stat(filename).st_size
            require(stat.S_ISREG(os.stat(filename).st_mode), "boot image is not a regular file")
            with open(filename, "rb") as image:
                size = os.fstat(image.fileno()).st_size
                offset, length = validate_boot(image)
                debug_shell = "present" if inspect_ramdisk(image, offset, length) else "absent"
                if not report:
                    image.seek(0)
                    digest = hashlib.sha256()
                    for block in iter(lambda: image.read(1024 * 1024), b""):
                        digest.update(block)
                    try:
                        record = select_record(filename, args[1] if len(args) == 2 else None)
                        check_record(record, digest.hexdigest(), size)
                    except (OSError, ValueError) as exc:
                        reasons.append(f"boot record refused: {exc}")
            if debug_shell == "present":
                reasons.append("ramdisk debug shell detected; persistent installation forbidden")
        except (OSError, ValueError, EOFError, struct.error, zlib.error) as exc:
            reasons.append(f"boot image inspection failed: {exc}")
    print(f"boot_img_bytes={size}")
    print(f"debug_shell={debug_shell}")
    print("verdict=" + ("forbidden" if reasons else "allowed"))
    for reason in reasons:
        print(f"reason={reason}")
    return 0 if report or not reasons else 2


def main():
    if len(sys.argv) >= 2 and sys.argv[1] == "gate":
        return gate(sys.argv[2:])
    if len(sys.argv) == 3 and sys.argv[1] == "validate":
        try:
            with open(sys.argv[2], "rb") as image:
                validate_boot(image)
        except (OSError, ValueError, struct.error) as exc:
            print(str(exc), file=sys.stderr)
            return 1
        return 0
    print("expected validate BOOT_IMG or gate [--report] BOOT_IMG [BOOT_RECORD]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
