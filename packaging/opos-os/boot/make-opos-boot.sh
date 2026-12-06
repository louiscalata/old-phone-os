#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
umask 077

prog=${0##*/}
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
repo=$(CDPATH='' cd -- "$script_dir/../../.." && pwd -P)
pins=${OPOS_BOOT_PINS:-"$script_dir/boot.pins"}
lock="$script_dir/../kernel/kernel.lock"

die() { local code=$1; shift; printf '%s: %s\n' "$prog" "$*" >&2; exit "$code"; }
refuse() { die 2 "$@"; }
usage() {
    cat <<EOF_USAGE
Usage: $prog [--route A|B|C] [options] INPUT OUT_BOOT_IMG
  A (default): local prebuilt image
    Sign-off file: INPUT.signoff (or the path in OPOS_BOOT_SIGNOFF)
    Keys: IMAGE_SHA256, ROOTFS_SHA256, MODULES_SHA256,
          ROOTFS_MODULES_MATCH=verified, INITRAMFS_DEBUG_SHELL=disabled
  B and C: unavailable pending verified local build inputs
EOF_USAGE
}

# Metadata is data only. Duplicate declarations fail closed.
get_key() {
    local file=$1 key=$2 value
    [ -f "$file" ] || refuse "missing metadata for $key"
    value=$(awk -v key="$key" '
        index($0, key "=") == 1 {
            value = substr($0, length(key) + 2)
            sub(/[[:space:]]+#.*/, "", value)
            sub(/[[:space:]]+$/, "", value)
            n++
        }
        END { if (n != 1) exit 1; print value }
    ' "$file" 2>/dev/null) || refuse "missing, unreadable or duplicate $key"
    [ -n "$value" ] && [ "$value" != UNSET ] || refuse "$key is empty or UNSET"
    printf '%s' "$value"
}

is_hash() { [[ $1 =~ ^[0-9a-f]{64}$ ]]; }
get_hash() {
    local value
    value=$(get_key "$1" "$2") || return "$?"
    is_hash "$value" || refuse "$2 must be a lowercase SHA-256"
    printf '%s' "$value"
}

digest() {
    python3 -I - "$1" <<'PY'
import hashlib
import sys

digest = hashlib.sha256()
with open(sys.argv[1], "rb") as stream:
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        digest.update(block)
print(digest.hexdigest())
PY
}

bytes() {
    python3 -I -c 'import os, sys; print(os.stat(sys.argv[1]).st_size)' "$1"
}

check_hash() {
    local actual
    actual=$(digest "$1" 2>/dev/null) || die 1 "cannot hash $3"
    [ "$actual" = "$2" ] || die "$4" "$3 SHA-256 mismatch"
}

validate_boot() {
    local verdict
    verdict=$(python3 -I - "$1" 2>&1 <<'PY'
import os
import struct
import sys

def require(ok, reason):
    if not ok:
        sys.exit(reason)

try:
    with open(sys.argv[1], "rb") as image:
        size = os.fstat(image.fileno()).st_size
        header = image.read(1660)
        require(header[:8] == b"ANDROID!", "bad Android magic")
        require(len(header) == 1660, "truncated v2 header")
        kernel, _, ramdisk, _, second, _, _, page, version, os_version = (
            struct.unpack_from("<10I", header, 8)
        )
        require(version == 2, "header version must be 2")
        require(page == 4096, "page size must be 4096")
        require(kernel > 0, "kernel is empty")
        require(0 < ramdisk < 41943040, "ramdisk size out of range")
        recovery_size, recovery_offset, header_size, dtb_size = (
            struct.unpack_from("<IQII", header, 1632)
        )
        require(header_size == 1660, "bad v2 header size")

        def padded(length):
            return (length + page - 1) // page * page

        offset = page + padded(kernel) + padded(ramdisk) + padded(second)
        if recovery_size:
            require(recovery_offset == offset, "bad recovery DTBO offset")
        offset += padded(recovery_size)
        require(offset + dtb_size <= size, "invalid DTB bounds")
        image.seek(offset)
        fdt = image.read(min(40, dtb_size))
        require(len(fdt) == 40 and fdt[:4] == b"\xd0\x0d\xfe\xed"
                and 40 <= struct.unpack_from(">I", fdt, 4)[0] <= dtb_size,
                "invalid FDT header")
        require(os_version != 0, "OS version is zero")
        cmdline = header[64:576].split(b"\0", 1)[0].split()
        for token in (b"androidboot.hardware=surfaceduo", b"datapart=/dev/sda6"):
            require(token in cmdline, "missing main cmdline token " + token.decode())
        require(size <= 100663296, f"image size {size} exceeds 100663296 bytes")
except OSError:
    print("cannot read boot image", file=sys.stderr)
    sys.exit(1)
PY
    ) || die "$2" "boot image validation failed${verdict:+: $verdict}"
}

route=A
dtb='' backup_sha='' dtb_sha='' provenance=''
while [ "$#" -gt 0 ]; do
    case $1 in
        -h|--help) usage; exit 0 ;;
        --route|--dtb|--backup-sha256|--dtb-sha256|--provenance)
            [ "$#" -ge 2 ] && [ -n "$2" ] || refuse "missing value for $1"
            case $1 in
                --route) route=$2 ;;
                --dtb) dtb=$2 ;;
                --backup-sha256) backup_sha=$2 ;;
                --dtb-sha256) dtb_sha=$2 ;;
                --provenance) provenance=$2 ;;
            esac
            shift 2 ;;
        --) shift; break ;;
        -*) refuse "unknown option" ;;
        *) break ;;
    esac
done
case $route in
    A) ;;
    # Keep B/C assembly unreachable until verified local build inputs are available.
    B|C) refuse "route unavailable pending verified local build inputs" ;;
    *) refuse "unknown route (expected A, B or C)" ;;
esac
[ "$#" -eq 2 ] || { usage >&2; refuse "expected INPUT and OUT_BOOT_IMG"; }
input=$1
output=$2
command -v python3 >/dev/null 2>&1 || die 1 "python3 is required"

case $route in
    A)
        [ -z "$dtb$backup_sha$dtb_sha$provenance" ] || refuse "route A accepts no DTB options"
        expected_hash=$(get_hash "$pins" A_SHA256)
        expected_bytes=$(get_key "$pins" A_BYTES)
        [[ $expected_bytes =~ ^[1-9][0-9]*$ ]] || refuse "A_BYTES must be a positive decimal byte count"
        [ -f "$input" ] || refuse "local prebuilt boot image is missing"
        case ${input##*/} in *$'\n'*|*$'\r'*) refuse "invalid prebuilt filename" ;; esac
        input_bytes=$(bytes "$input" 2>/dev/null) || die 1 "cannot size prebuilt boot image"
        [ "$input_bytes" = "$expected_bytes" ] || refuse "A_BYTES mismatch (measured $input_bytes bytes)"
        check_hash "$input" "$expected_hash" A_SHA256 2
        validate_boot "$input" 2

        signoff=${OPOS_BOOT_SIGNOFF:-"$input.signoff"}
        signed_hash=$(get_hash "$signoff" IMAGE_SHA256)
        [ "$signed_hash" = "$expected_hash" ] || refuse "sign-off IMAGE_SHA256 mismatch"
        rootfs_sha=$(get_hash "$signoff" ROOTFS_SHA256)
        modules_sha=$(get_hash "$signoff" MODULES_SHA256)
        [ "$(get_key "$signoff" ROOTFS_MODULES_MATCH)" = verified ] ||
            refuse "matching rootfs and kernel modules need verified sign-off"
        [ "$(get_key "$signoff" INITRAMFS_DEBUG_SHELL)" = disabled ] ||
            refuse "initramfs debug shell policy needs disabled sign-off"
        pin_names=A_SHA256,A_BYTES
        protected=("$input" "$signoff")
        ;;
    B|C)
        if [ "$route" = C ]; then
            [ -z "$backup_sha$dtb_sha" ] || refuse "route C uses the C_DTB_SHA256 pin"
            dtb_sha=$(get_hash "$pins" C_DTB_SHA256)
        else
            [ -z "$provenance" ] || refuse "route B does not use source DTB provenance"
            is_hash "$backup_sha" || refuse "route B requires --backup-sha256 HEX"
            is_hash "$dtb_sha" || refuse "route B requires --dtb-sha256 HEX"
        fi
        kernel_sha=$(get_hash "$pins" KERNEL_SHA256)
        ramdisk_sha=$(get_hash "$pins" RAMDISK_SHA256)
        packer_sha=$(get_hash "$pins" PACKER_SHA256)
        patch_sha=$(get_hash "$pins" PATCH_0005_SHA256)
        port_repo=$(get_key "$lock" PORT_REPO)
        port_commit=$(get_key "$lock" PORT_COMMIT)
        [[ $port_commit =~ ^[0-9a-f]{40}$ ]] || refuse "invalid PORT_COMMIT"
        [ -n "$dtb" ] && [ -f "$dtb" ] || refuse "a local --dtb file is required"
        check_hash "$dtb" "$dtb_sha" "DTB" 2

        if [ "$route" = C ]; then
            [ -f "$provenance" ] || refuse "route C needs a DTB provenance file"
            kernel_commit=$(get_key "$lock" KERNEL_COMMIT)
            build_image=$(get_key "$lock" BUILD_IMAGE)
            [[ $kernel_commit =~ ^[0-9a-f]{40}$ ]] || refuse "invalid KERNEL_COMMIT"
            [[ $build_image =~ @sha256:[0-9a-f]{64}$ ]] || refuse "invalid BUILD_IMAGE digest"
            [ "$(get_key "$provenance" DTB_SHA256)" = "$dtb_sha" ] ||
                refuse "provenance DTB_SHA256 mismatch"
            [ "$(get_key "$provenance" KERNEL_COMMIT)" = "$kernel_commit" ] ||
                refuse "provenance KERNEL_COMMIT mismatch"
            [ "$(get_key "$provenance" BUILD_IMAGE)" = "$build_image" ] ||
                refuse "provenance BUILD_IMAGE mismatch"
            provenance_model=$(get_key "$provenance" DTB_MODEL)
            [[ $provenance_model == *'SM8150 v2 SoC' ]] ||
                refuse "provenance DTB_MODEL mismatch"
            [ "$(get_key "$provenance" DTB_BOARD_ID)" = '0 0' ] ||
                refuse "provenance DTB_BOARD_ID mismatch"
            [ "$(get_key "$provenance" overlay_compat)" = verified ] ||
                refuse "source DTB overlay compatibility needs verification"
        fi

        [ -d "$input" ] || refuse "kernel output directory is missing"
        kernel=$input/Image.gz
        [ -f "$kernel" ] || kernel=$input/arch/arm64/boot/Image.gz
        [ -f "$kernel" ] || refuse "Image.gz is missing"
        ramdisk=$input/initramfs-halium.img
        [ -f "$ramdisk" ] || ramdisk=$input/boot.img
        [ -f "$ramdisk" ] || refuse "Halium ramdisk source is missing"
        check_hash "$kernel" "$kernel_sha" KERNEL_SHA256 2
        check_hash "$ramdisk" "$ramdisk_sha" RAMDISK_SHA256 2

        command -v fdtget >/dev/null 2>&1 || die 1 "fdtget is required"
        model=$(fdtget -t s -- "$dtb" / model 2>/dev/null) || refuse "cannot read DTB model"
        [[ $model == *'SM8150 v2 SoC' ]] || refuse "DTB model is not the SM8150 v2 SoC wildcard"
        board_id=$(fdtget -t u -- "$dtb" / qcom,board-id 2>/dev/null) || refuse "cannot read DTB board ID"
        [ "$board_id" = '0 0' ] || refuse "DTB board ID must be 0 0"
        if [ "$route" = C ]; then
            [ "$model" = "$provenance_model" ] ||
                refuse "DTB model differs from provenance"
        fi
        command -v git >/dev/null 2>&1 || die 1 "git is required"
        pin_names=KERNEL_SHA256,RAMDISK_SHA256,PACKER_SHA256,PATCH_0005_SHA256,PORT_REPO,PORT_COMMIT
        protected=("$kernel" "$ramdisk" "$dtb")
        if [ "$route" = C ]; then
            pin_names=$pin_names,C_DTB_SHA256,KERNEL_COMMIT,BUILD_IMAGE
            protected+=("$provenance")
        fi
        ;;
esac

# Resolve directory symlinks and reject destination aliases before staging.
output=$(python3 -I - "$output" "$route" "$repo" "$pins" "$lock" "${protected[@]}" <<'PY'
import os
import sys

name, route, repo, *inputs = sys.argv[1:]
parent, base = os.path.split(name)
if base in ("", ".", "..") or any(c in base for c in "\n\r\\"):
    sys.exit(2)
parent = os.path.realpath(parent or ".")
if route == "B" and os.path.commonpath([parent, repo]) == repo:
    sys.exit(2)
out = os.path.join(parent, base)
for dest in (out, out + ".sha256", out + ".boot-record.txt"):
    if os.path.islink(dest) or (os.path.exists(dest) and not os.path.isfile(dest)):
        sys.exit(2)
    for source in inputs:
        if os.path.realpath(source) == dest:
            sys.exit(2)
        if os.path.exists(dest) and os.path.exists(source) and os.path.samefile(dest, source):
            sys.exit(2)
print(out)
PY
) || refuse "output destination is invalid, aliases an input, or is inside the repository for route B"

mkdir -p -- "${output%/*}" 2>/dev/null || die 1 "cannot create output directory"
stage=$(mktemp -d "${output%/*}/.opos-boot.XXXXXX" 2>/dev/null) || die 1 "cannot create staging directory"
# Only the directory allocated by mktemp is eligible for recursive cleanup.
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM
staged=$stage/boot.img

if [ "$route" = A ]; then
    cp -- "$input" "$staged" 2>/dev/null || die 1 "cannot stage prebuilt boot image"
    check_hash "$staged" "$expected_hash" "staged boot image" 1
else
    # Freeze the checked payloads before giving the unchanged port tool access.
    for payload in kernel ramdisk dtb; do
        cp -- "${!payload}" "$stage/$payload" 2>/dev/null || die 1 "cannot stage $payload"
        hash_var=${payload}_sha
        check_hash "$stage/$payload" "${!hash_var}" "staged $payload" 1
    done
    kernel_bytes=$(bytes "$stage/kernel")
    ramdisk_bytes=$(bytes "$stage/ramdisk")
    dtb_bytes=$(bytes "$stage/dtb")
    port=$stage/port
    mkdir -- "$port"
    (
        git -C "$port" init -q &&
        git -C "$port" fetch -q --no-tags --depth 1 "$port_repo" "$port_commit" &&
        git -C "$port" checkout -q --detach FETCH_HEAD
    ) >/dev/null 2>&1 || die 1 "pinned port fetch or checkout failed"
    [ "$(git -C "$port" rev-parse HEAD 2>/dev/null)" = "$port_commit" ] ||
        die 1 "port commit mismatch"
    packer=$port/tools/make-boot-image.sh
    [ -f "$packer" ] || die 1 "pinned port packer is missing"
    check_hash "$packer" "$packer_sha" PACKER_SHA256 2
    patches=()
    while IFS= read -r -d '' patch; do
        patches+=("$patch")
    done < <(find "$port" -type f -name '0005*.patch' -print0)
    [ "${#patches[@]}" -eq 1 ] || die 1 "expected one port patch 0005"
    check_hash "${patches[0]}" "$patch_sha" PATCH_0005_SHA256 2
    # The pinned packer applies 0005 or verifies the already-patched ramdisk.
    (
        cd -- "$port"
        export TMPDIR="$stage"
        bash "$packer" "$stage/kernel" "$stage/ramdisk" "$stage/dtb" "$staged"
    ) >/dev/null 2>&1 || die 1 "port packer failed assembly or ramdisk patch verification"
fi

validate_boot "$staged" 1
result_hash=$(digest "$staged" 2>/dev/null) || die 1 "cannot hash staged image"
result_bytes=$(bytes "$staged" 2>/dev/null) || die 1 "cannot size staged image"
printf '%s  %s\n' "$result_hash" "${output##*/}" >"$stage/sha256"
{
    printf 'format=2\nroute=%s\npins=%s\n' "$route" "$pin_names"
    printf 'boot_img=%s\nboot_img_bytes=%s\nboot_img_sha256=%s\n' "${output##*/}" "$result_bytes" "$result_hash"
    if [ "$route" = A ]; then
        printf 'prebuilt=%s\nprebuilt_bytes=%s\nprebuilt_sha256=%s\n' "${input##*/}" "$input_bytes" "$expected_hash"
        printf 'rootfs_sha256=%s\nmodules_sha256=%s\n' "$rootfs_sha" "$modules_sha"
    else
        printf 'kernel_bytes=%s\nkernel_sha256=%s\nramdisk_source_bytes=%s\nramdisk_source_sha256=%s\n' \
            "$kernel_bytes" "$kernel_sha" "$ramdisk_bytes" "$ramdisk_sha"
        printf 'dtb_bytes=%s\ndtb_sha256=%s\nport_commit=%s\npacker_sha256=%s\npatch_0005_sha256=%s\n' \
            "$dtb_bytes" "$dtb_sha" "$port_commit" "$packer_sha" "$patch_sha"
        if [ "$route" = B ]; then
            printf 'owner_backup_sha256=%s\n' "$backup_sha"
        else
            printf 'kernel_commit=%s\nbuild_image=%s\noverlay_compat=verified\n' "$kernel_commit" "$build_image"
        fi
    fi
    printf 'flashed=no\nnote=image built only; first boot is host-assisted RAM boot under the accepted ADR\n'
} >"$stage/record"

chmod 600 "$staged" "$stage/sha256" "$stage/record"
# Readers verify the image against its published checksum after any interrupted run.
python3 -I - "$stage" "$output" <<'PY' 2>/dev/null || die 1 "cannot publish boot artifacts"
import os
import sys

stage, output = sys.argv[1:]
for source, suffix in (("sha256", ".sha256"), ("record", ".boot-record.txt"), ("boot.img", "")):
    os.replace(os.path.join(stage, source), output + suffix)
PY
printf '%s: route %s staged %s (%s bytes, SHA-256 %s)\n' "$prog" "$route" "${output##*/}" "$result_bytes" "$result_hash"
