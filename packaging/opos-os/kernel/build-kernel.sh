#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-kernel.sh OUTDIR — build the OPOS kernel from pinned upstream sources.
#
# Everything fetched here is a BUILD INPUT at a pinned commit; no upstream code
# is vendored into this repository. Flick (github.com/ruapotato/Flick) is never
# fetched or copied.
#
# Steps:
#   1. shallow-fetch the kernel, the Droidian port and the config fragments at
#      their pinned commits into OUTDIR/src and verify each HEAD == pin
#   2. copy the build inputs into a scratch layout with kernel and fragments
#      at ../surface-duo-oss-kernel.msm-4.14 and ../common_fragments relative
#      to kernel-packaging
#   3. apply kernel-packaging/patches (KERNEL_PATCHES) to the kernel copy
#   4. run the pinned BUILD_IMAGE exactly as kernel-packaging/README.md documents
#   5. collect debs, Image.gz and the halium initramfs into OUTDIR/kernel/ and
#      write kernel-record.txt
#
# Requires: bash, git, docker (amd64 host), coreutils.

set -euo pipefail
export LC_ALL=C
umask 022

readonly SCRIPT_NAME=${0##*/}
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
readonly SCRIPT_DIR
readonly LOCK_FILE="$SCRIPT_DIR/kernel.lock"

die() { printf '%s: error: %s\n' "$SCRIPT_NAME" "$*" >&2; exit 1; }
info() { printf '%s: %s\n' "$SCRIPT_NAME" "$*"; }

utc_now() { date -u '+%Y-%m-%dT%H:%M:%SZ'; }

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum -- "$1" | cut -d' ' -f1
    else
        shasum -a 256 -- "$1" | cut -d' ' -f1
    fi
}

# ---------------------------------------------------------------- arguments ---
[ "$#" -eq 1 ] || die "usage: $SCRIPT_NAME OUTDIR"
case $1 in
    -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
esac
[ -n "$1" ] || die "usage: $SCRIPT_NAME OUTDIR"
mkdir -p -- "$1" || die "cannot create OUTDIR '$1'"
OUTDIR=$(CDPATH='' cd -- "$1" && pwd -P)

[ -f "$LOCK_FILE" ] || die "missing pin file $LOCK_FILE"

# ------------------------------------------------------------- read the pins ---
# KEY=VALUE, '#' comments, values may hold space separated lists.
lock_get() {
    local key=$1 value
    value=$(awk -v key="$key" '
        {
            line = $0
            sub(/^[[:space:]]*/, "", line)
            if (index(line, key "=") == 1) {
                count++
                value = substr(line, length(key) + 2)
                sub(/[[:space:]]#.*$/, "", value)
                sub(/[[:space:]]+$/, "", value)
                if (value ~ /^".*"$/)
                    value = substr(value, 2, length(value) - 2)
            }
        }
        END {
            if (count != 1)
                exit 1
            print value
        }
    ' "$LOCK_FILE") || die "pin $key missing or duplicated in $LOCK_FILE"
    [ -n "$value" ] && [ "$value" != UNSET ] || die "pin $key is empty or UNSET"
    printf '%s\n' "$value"
}

KERNEL_REPO=$(lock_get KERNEL_REPO)
KERNEL_BRANCH=$(lock_get KERNEL_BRANCH)
KERNEL_COMMIT=$(lock_get KERNEL_COMMIT)
PORT_REPO=$(lock_get PORT_REPO)
PORT_COMMIT=$(lock_get PORT_COMMIT)
FRAGMENTS_REPO=$(lock_get FRAGMENTS_REPO)
FRAGMENTS_BRANCH=$(lock_get FRAGMENTS_BRANCH)
FRAGMENTS_COMMIT=$(lock_get FRAGMENTS_COMMIT)
BUILD_IMAGE=$(lock_get BUILD_IMAGE)
BUILD_IMAGE_TAG=$(lock_get BUILD_IMAGE_TAG)
BUILD_IMAGE_TAG_DATE=$(lock_get BUILD_IMAGE_TAG_DATE)
MAX_IMAGE_GZ_BYTES=$(lock_get MAX_IMAGE_GZ_BYTES)
read -r -a KERNEL_PATCHES <<<"$(lock_get KERNEL_PATCHES)"

[ ${#KERNEL_PATCHES[@]} -gt 0 ] || die "KERNEL_PATCHES is empty"

readonly KERNEL_DIR_NAME=surface-duo-oss-kernel.msm-4.14
readonly FRAGMENTS_DIR_NAME=common_fragments
readonly PORT_DIR_NAME=surfaceduo-droidian

SRC=$OUTDIR/src
WORK=$OUTDIR/work
KERNEL_OUT=$OUTDIR/kernel
LOGDIR=$OUTDIR/logs
rm -rf -- "$WORK"
mkdir -p -- "$SRC" "$WORK" "$KERNEL_OUT" "$LOGDIR"

KERNEL_TREE=$SRC/$KERNEL_DIR_NAME
FRAGMENTS_TREE=$SRC/$FRAGMENTS_DIR_NAME
PORT_TREE=$SRC/$PORT_DIR_NAME
KP_DIR=$PORT_TREE/kernel-packaging
PATCH_DIR=$KP_DIR/patches

# --------------------------------------------------------------- prerequisites ---
command -v git >/dev/null 2>&1 || die "git not found"
command -v docker >/dev/null 2>&1 || die "docker not found (amd64 host required)"
docker info >/dev/null 2>&1 || die "docker daemon not reachable"
case $(uname -m) in
    x86_64|amd64) : ;;
    *) info "warning: host arch is $(uname -m); the pinned image is amd64" ;;
esac

# ------------------------------------------------------------- fetch helpers ---
# Shallow-fetch a repo at an exact commit. No clone, no tags, no history.
fetch_at_commit() {
    local dest=$1 repo=$2 commit=$3 name=$4
    [ -d "$dest/.git" ] || { rm -rf -- "$dest"; mkdir -p -- "$dest"; }
    info "fetching $name at $commit"
    (
        cd -- "$dest"
        git init -q
        git config --local advice.detachedHead false
        git remote add origin "$repo" 2>/dev/null || git remote set-url origin "$repo"
        git fetch --depth 1 --no-tags origin "$commit"
        git checkout -q --force FETCH_HEAD
        git rev-parse HEAD
    ) >"$LOGDIR/fetch-$name.log" 2>&1 || {
        cat -- "$LOGDIR/fetch-$name.log" >&2
        die "fetch of $name failed"
    }
    local head
    head=$(git -C "$dest" rev-parse HEAD)
    [ "$head" = "$commit" ] || die "$name HEAD is $head, expected $commit"
    info "$name pinned at $head"
}

fetch_at_commit "$KERNEL_TREE" "$KERNEL_REPO" "$KERNEL_COMMIT" kernel
fetch_at_commit "$PORT_TREE" "$PORT_REPO" "$PORT_COMMIT" port
fetch_at_commit "$FRAGMENTS_TREE" "$FRAGMENTS_REPO" "$FRAGMENTS_COMMIT" fragments

# ----------------------------------------------------- prepare the build layout ---
# Copy the inputs as siblings so the fetched trees stay pristine.
# setup.sh may fetch unpinned sources, so skip it. Whether debian/rules
# requires it is unverified.
BUILD_ROOT=$WORK/build
KP_BUILD=$BUILD_ROOT/kernel-packaging
KERNEL_BUILD=$BUILD_ROOT/$KERNEL_DIR_NAME
FRAGMENTS_BUILD=$BUILD_ROOT/$FRAGMENTS_DIR_NAME
mkdir -p -- "$KP_BUILD" "$KERNEL_BUILD" "$FRAGMENTS_BUILD"
cp -a -- "$KP_DIR/." "$KP_BUILD/"
cp -a -- "$KERNEL_TREE/." "$KERNEL_BUILD/"
cp -a -- "$FRAGMENTS_TREE/." "$FRAGMENTS_BUILD/"
[ -f "$KP_BUILD/setup.sh" ] || die "kernel-packaging/setup.sh missing in the port tree"
[ -d "$KP_BUILD/patches" ] || die "kernel-packaging/patches missing in the port tree"

# --------------------------------------------------------------- apply patches ---
for patch in "${KERNEL_PATCHES[@]}"; do
    [ -f "$PATCH_DIR/$patch" ] || die "patch $patch not found in $PATCH_DIR"
done
for patch in "${KERNEL_PATCHES[@]}"; do
    info "applying $patch"
    git -C "$KERNEL_BUILD" apply --check --verbose "$PATCH_DIR/$patch" \
        >"$LOGDIR/patch-$patch.log" 2>&1 || {
        cat -- "$LOGDIR/patch-$patch.log" >&2
        die "git apply --check failed for $patch"
    }
    git -C "$KERNEL_BUILD" apply --verbose "$PATCH_DIR/$patch" \
        >>"$LOGDIR/patch-$patch.log" 2>&1 || {
        cat -- "$LOGDIR/patch-$patch.log" >&2
        die "git apply failed for $patch"
    }
done

# ------------------------------------------------- run the pinned build image ---
# kernel-packaging/README.md: install linux-packaging-snippets, then
#   rm -f debian/control && debian/rules debian/control &&
#   RELENG_HOST_ARCH=arm64 releng-build-package
# The build runs inside the container with the work tree mounted at /work.
BUILD_LOG=$LOGDIR/build.log
DOCKER_BUILD_LOG=$LOGDIR/docker-build.log
info "pulling $BUILD_IMAGE"
docker pull --quiet "$BUILD_IMAGE" >"$LOGDIR/pull.log" 2>&1 || {
    cat -- "$LOGDIR/pull.log" >&2
    die "docker pull failed"
}
IMAGE_ID=$(docker image inspect --format '{{.Id}}' "$BUILD_IMAGE")
IMAGE_REPO_DIGESTS=$(docker image inspect --format '{{range .RepoDigests}}{{println .}}{{end}}' "$BUILD_IMAGE" | tr -d '\r')

DOCKER_CONTEXT=$WORK/docker-ctx
mkdir -- "$DOCKER_CONTEXT"
DOCKERFILE=$DOCKER_CONTEXT/Dockerfile.build
cat >"$DOCKERFILE" <<'DOCKERFILE_EOF'
# SPDX-License-Identifier: GPL-3.0-or-later
# Generated by build-kernel.sh; runs the pinned Droidian build-essential image
# exactly as kernel-packaging/README.md documents.
ARG BUILD_IMAGE
FROM ${BUILD_IMAGE}
USER root
ENV DEBIAN_FRONTEND=noninteractive
ENV container=docker
WORKDIR /work/kernel-packaging
RUN apt-get update \
 && apt-get install -y --no-install-recommends linux-packaging-snippets \
 && rm -rf /var/lib/apt/lists/*
CMD ["/bin/bash", "-c", "set -eux; rm -f debian/control; debian/rules debian/control; RELENG_HOST_ARCH=arm64 releng-build-package"]
DOCKERFILE_EOF

info "building kernel package (this takes a while)"
set +e
docker build \
    --pull=false \
    --file "$DOCKERFILE" \
    --build-arg "BUILD_IMAGE=$BUILD_IMAGE" \
    --tag opos-kernel-build:local \
    "$DOCKER_CONTEXT" >"$DOCKER_BUILD_LOG" 2>&1
BUILD_RC=$?
set -e
if [ "$BUILD_RC" -ne 0 ]; then
    tail -n 60 -- "$DOCKER_BUILD_LOG" >&2
    die "docker image build failed (see $DOCKER_BUILD_LOG)"
fi

# Run the build inside a container with the work tree mounted read-write.
set +e
docker run --rm \
    --env DEBIAN_FRONTEND=noninteractive \
    --env RELENG_HOST_ARCH=arm64 \
    --volume "$BUILD_ROOT:/work" \
    --workdir /work/kernel-packaging \
    opos-kernel-build:local >"$BUILD_LOG" 2>&1
RUN_RC=$?
set -e
if [ "$RUN_RC" -ne 0 ]; then
    tail -n 60 -- "$BUILD_LOG" >&2
    die "releng-build-package failed (see $BUILD_LOG)"
fi

# ------------------------------------------------------------- collect output ---
DEBS_DIR=$KERNEL_OUT/debs
mkdir -p -- "$DEBS_DIR"
found_deb=0
while IFS= read -r -d '' deb; do
    cp -a -- "$deb" "$DEBS_DIR/"
    found_deb=$((found_deb + 1))
done < <(find "$BUILD_ROOT" -type f -name '*.deb' -print0)
[ "$found_deb" -gt 0 ] || die "no .deb produced by the build"
info "collected $found_deb .deb file(s)"

# Image.gz: prefer the build tree, fall back to the linux-image deb.
IMAGE_GZ=$KERNEL_OUT/Image.gz
select_image_candidate() {
    local description=$1 extra
    candidate=
    IFS= read -r -d '' candidate || return 0
    if IFS= read -r -d '' extra; then
        {
            printf '  %q\n' "$candidate" "$extra"
            while IFS= read -r -d '' extra; do
                printf '  %q\n' "$extra"
            done
        } >&2
        die "multiple $description candidates"
    fi
}

image_candidates=$WORK/image-candidates
find "$BUILD_ROOT" -type f -path '*arch/arm64/boot/Image.gz' -print0 \
    | sort -z >"$image_candidates" || die "cannot list build tree Image.gz candidates"
select_image_candidate "build tree Image.gz" <"$image_candidates"
if [ -n "$candidate" ]; then
    cp -- "$candidate" "$IMAGE_GZ"
else
    info "Image.gz not in the build tree; extracting from the linux-image deb"
    local_img=$(find "$DEBS_DIR" -type f -name 'linux-image-*_*.deb' | sort | tail -n 1)
    [ -n "$local_img" ] || die "no linux-image deb to extract Image.gz from"
    tmpd=$(mktemp -d "$WORK/img.XXXXXX")
    ( cd -- "$tmpd" && ar x "$local_img" ) || die "ar x failed on $local_img"
    data=$(find "$tmpd" -type f -name 'data.tar*' | sort | tail -n 1)
    [ -n "$data" ] || die "no data.tar in $local_img"
    mkdir -p -- "$tmpd/x"
    tar -xf "$data" -C "$tmpd/x"
    find "$tmpd/x" -type f \( -path '*boot/Image.gz' -o -path '*boot/vmlinuz*' \) -print0 \
        | sort -z >"$image_candidates" || die "cannot list image candidates inside $local_img"
    select_image_candidate "image inside $local_img" <"$image_candidates"
    [ -n "$candidate" ] || die "no Image.gz inside $local_img"
    cp -- "$candidate" "$IMAGE_GZ"
fi
[ -s "$IMAGE_GZ" ] || die "Image.gz is empty"

# Size guard: decompressed Image must be < 60 MiB.
decomp=$WORK/Image.decomp
rm -f -- "$decomp"
gunzip -c -- "$IMAGE_GZ" >"$decomp" || die "Image.gz failed gunzip validation"
img_bytes=$(wc -c <"$decomp" | tr -d '[:space:]')
if [ "$img_bytes" -ge "$MAX_IMAGE_GZ_BYTES" ]; then
    die "decompressed kernel image is $img_bytes bytes, limit is $MAX_IMAGE_GZ_BYTES"
fi
info "kernel image decompressed size: $img_bytes bytes"
rm -f -- "$decomp"

# Halium initramfs from linux-initramfs-halium-generic, else from boot.img.
INITRD=$KERNEL_OUT/initramfs-halium.img
initrd_done=0
initrd_deb=$(find "$DEBS_DIR" -type f -name 'linux-initramfs-halium-generic_*.deb' | sort | tail -n 1)
if [ -n "$initrd_deb" ]; then
    tmpd=$(mktemp -d "$WORK/initrd.XXXXXX")
    ( cd -- "$tmpd" && ar x "$initrd_deb" ) || die "ar x failed on $initrd_deb"
    data=$(find "$tmpd" -type f -name 'data.tar*' | sort | tail -n 1)
    [ -n "$data" ] || die "no data.tar in $initrd_deb"
    mkdir -p -- "$tmpd/x"
    tar -xf "$data" -C "$tmpd/x"
    found=0
    while IFS= read -r -d '' candidate; do
        cp -- "$candidate" "$INITRD"
        found=1
    done < <(find "$tmpd/x" -type f \( -path '*boot/initrd.img*' -o -name 'initramfs*' \) -print0)
    [ "$found" -eq 1 ] || die "no initramfs inside $initrd_deb"
    initrd_done=1
    info "halium initramfs taken from $initrd_deb"
fi
if [ "$initrd_done" -ne 1 ]; then
    info "no halium initramfs deb; extracting from the linux-bootimage deb"
    boot_deb=$(find "$DEBS_DIR" -type f -name 'linux-bootimage*_*.deb' | sort | tail -n 1)
    [ -n "$boot_deb" ] || die "neither linux-initramfs-halium-generic nor linux-bootimage deb found"
    tmpd=$(mktemp -d "$WORK/boot.XXXXXX")
    ( cd -- "$tmpd" && ar x "$boot_deb" ) || die "ar x failed on $boot_deb"
    data=$(find "$tmpd" -type f -name 'data.tar*' | sort | tail -n 1)
    [ -n "$data" ] || die "no data.tar in $boot_deb"
    mkdir -p -- "$tmpd/x"
    tar -xf "$data" -C "$tmpd/x"
    bootimg=$(find "$tmpd/x" -type f -name 'boot.img' | head -n 1)
    [ -n "$bootimg" ] || die "no boot.img inside $boot_deb"
    cp -- "$bootimg" "$WORK/boot.img"
    # The halium ramdisk is the second image in the boot.img container; the
    # boot.img tooling lane unpacks it properly. Record it for that lane.
    cp -- "$bootimg" "$KERNEL_OUT/boot.img"
    initrd_done=1
    info "boot.img recorded from $boot_deb for the boot-image lane"
fi
[ "$initrd_done" -eq 1 ] || die "no initramfs collected"

# ------------------------------------------------------------------- record ---
RECORD=$KERNEL_OUT/kernel-record.txt
{
    printf '# OPOS kernel build record\n'
    printf 'generated_utc=%s\n' "$(utc_now)"
    printf 'host_arch=%s\n' "$(uname -m)"
    printf 'kernel_repo=%s\n' "$KERNEL_REPO"
    printf 'kernel_branch=%s\n' "$KERNEL_BRANCH"
    printf 'kernel_commit=%s\n' "$KERNEL_COMMIT"
    printf 'port_repo=%s\n' "$PORT_REPO"
    printf 'port_commit=%s\n' "$PORT_COMMIT"
    printf 'fragments_repo=%s\n' "$FRAGMENTS_REPO"
    printf 'fragments_branch=%s\n' "$FRAGMENTS_BRANCH"
    printf 'fragments_commit=%s\n' "$FRAGMENTS_COMMIT"
    printf 'build_image=%s\n' "$BUILD_IMAGE"
    printf 'build_image_tag=%s\n' "$BUILD_IMAGE_TAG"
    printf 'build_image_tag_date=%s\n' "$BUILD_IMAGE_TAG_DATE"
    printf 'build_image_id=%s\n' "$IMAGE_ID"
    printf 'build_image_repo_digests=%s\n' "$(printf '%s' "$IMAGE_REPO_DIGESTS" | tr '\n' ' ')"
    printf 'kernel_patches=%s\n' "${KERNEL_PATCHES[*]}"
    printf 'kernel_image_decompressed_bytes=%s\n' "$img_bytes"
    printf 'max_image_bytes=%s\n' "$MAX_IMAGE_GZ_BYTES"
    printf '\n# sha256 of every collected file\n'
    find "$KERNEL_OUT" -type f ! -name kernel-record.txt -print0 \
        | sort -z \
        | while IFS= read -r -d '' f; do
            printf '%s  %s\n' "$(sha256_of "$f")" "${f#"$KERNEL_OUT"/}"
        done
} >"$RECORD"

info "kernel artifacts in $KERNEL_OUT"
info "record written to $RECORD"
