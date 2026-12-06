#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-kernel.sh OUTDIR — build the OPOS kernel from pinned upstream sources.
#
# The source repositories are fetched at pinned commits; no upstream code is
# vendored into this repository. Flick (github.com/ruapotato/Flick) is never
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
patch_list=$(lock_get KERNEL_PATCHES)
read -r -a KERNEL_PATCHES <<<"$patch_list"

[ ${#KERNEL_PATCHES[@]} -gt 0 ] || die "KERNEL_PATCHES is empty"
for pin in KERNEL_COMMIT PORT_COMMIT FRAGMENTS_COMMIT; do
    [[ ${!pin} =~ ^[0-9a-f]{40}$ ]] || die "pin $pin must be a full commit SHA"
done
[[ $BUILD_IMAGE =~ ^[^[:space:]@]+@sha256:[0-9a-f]{64}$ ]] \
    || die "pin BUILD_IMAGE must include a SHA-256 digest"
[ "$MAX_IMAGE_GZ_BYTES" -gt 0 ] 2>/dev/null \
    || die "pin MAX_IMAGE_GZ_BYTES must be a positive integer"

# --------------------------------------------------------------- prerequisites ---
for tool in git docker ar tar find sort gunzip; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool not found"
done
command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 \
    || die "sha256sum or shasum is required"
docker info >/dev/null 2>&1 || die "docker daemon not reachable"
case $(uname -m) in
    x86_64|amd64) : ;;
    *) info "warning: host arch is $(uname -m); the pinned image is amd64" ;;
esac

readonly KERNEL_DIR_NAME=surface-duo-oss-kernel.msm-4.14
readonly FRAGMENTS_DIR_NAME=common_fragments
readonly PORT_DIR_NAME=surfaceduo-droidian

mkdir -p -- "$1" || die "cannot create OUTDIR '$1'"
OUTDIR=$(CDPATH='' cd -- "$1" && pwd -P)
SRC=$OUTDIR/src
WORK=$OUTDIR/work
KERNEL_OUT=$OUTDIR/kernel
LOGDIR=$OUTDIR/logs

# Check the whole output directory before removing any previous build files.
[ ! -L "$KERNEL_OUT" ] || die "unexpected kernel output symlink: $KERNEL_OUT"
if [ -e "$KERNEL_OUT" ]; then
    [ -d "$KERNEL_OUT" ] || die "unexpected kernel output entry: $KERNEL_OUT"
    [ -r "$KERNEL_OUT" ] && [ -x "$KERNEL_OUT" ] || die "cannot inspect $KERNEL_OUT"
fi
old_kernel_files=()
shopt -s dotglob nullglob
for entry in "$KERNEL_OUT"/*; do
    [ ! -L "$entry" ] || die "unexpected kernel output symlink: $entry"
    case ${entry##*/} in
        boot.img|Image.gz|initramfs-halium.img|kernel-record.txt)
            [ -f "$entry" ] || die "unexpected kernel output entry: $entry"
            old_kernel_files+=("$entry")
            ;;
        debs)
            [ -d "$entry" ] || die "unexpected kernel output entry: $entry"
            [ -r "$entry" ] && [ -x "$entry" ] || die "cannot inspect $entry"
            for deb in "$entry"/*; do
                [[ $deb == *.deb && -f $deb && ! -L $deb ]] \
                    || die "unexpected kernel output entry: $deb"
                old_kernel_files+=("$deb")
            done
            ;;
        *) die "unexpected kernel output entry: $entry" ;;
    esac
done
shopt -u dotglob nullglob

rm -rf -- "$WORK" || die "cannot clear $WORK; check ownership and permissions of files left by the build container"
if [ "${#old_kernel_files[@]}" -gt 0 ]; then
    rm -f -- "${old_kernel_files[@]}" || die "cannot clear artifacts in $KERNEL_OUT; check ownership and permissions"
fi
mkdir -p -- "$SRC" "$WORK" "$KERNEL_OUT" "$LOGDIR"

KERNEL_TREE=$SRC/$KERNEL_DIR_NAME
FRAGMENTS_TREE=$SRC/$FRAGMENTS_DIR_NAME
PORT_TREE=$SRC/$PORT_DIR_NAME
KP_DIR=$PORT_TREE/kernel-packaging
PATCH_DIR=$KP_DIR/patches

# ------------------------------------------------------------- fetch helpers ---
# Shallow-fetch a repo at an exact commit. No clone, no tags, no history.
fetch_at_commit() {
    local dest=$1 repo=$2 commit=$3 name=$4 head status
    if [ ! -d "$dest/.git" ]; then
        rm -rf -- "$dest"
        mkdir -p -- "$dest"
    fi
    info "fetching $name at $commit"
    (
        cd -- "$dest" &&
        git init -q &&
        git config --local advice.detachedHead false &&
        { git remote add origin "$repo" 2>/dev/null || git remote set-url origin "$repo"; } &&
        git fetch --depth 1 --no-tags origin "$commit" &&
        git checkout -q --force FETCH_HEAD &&
        git reset --hard "$commit" &&
        git clean -ffdx
    ) >"$LOGDIR/fetch-$name.log" 2>&1 || {
        cat -- "$LOGDIR/fetch-$name.log" >&2
        die "fetch of $name failed"
    }
    head=$(git -C "$dest" rev-parse HEAD)
    [ "$head" = "$commit" ] || die "$name HEAD is $head, expected $commit"
    status=$(git -C "$dest" status --porcelain --ignored --untracked-files=all) \
        || die "cannot verify $name source tree"
    if [ -n "$status" ]; then
        printf '%s\n' "$status" >&2
        die "$name source tree is dirty after checkout"
    fi
    info "$name pinned at $head"
}

fetch_at_commit "$KERNEL_TREE" "$KERNEL_REPO" "$KERNEL_COMMIT" kernel
fetch_at_commit "$PORT_TREE" "$PORT_REPO" "$PORT_COMMIT" port
fetch_at_commit "$FRAGMENTS_TREE" "$FRAGMENTS_REPO" "$FRAGMENTS_COMMIT" fragments

# ----------------------------------------------------- prepare the build layout ---
# Copy the inputs as siblings so the fetched trees stay pristine.
# setup.sh may fetch unpinned sources, so skip it. Whether debian/rules
# requires it is unverified.
# Keep Git metadata in the kernel and fragments copies because upstream build
# use of Git, including for kernel versioning, has not been verified.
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
# APT inputs for linux-packaging-snippets and releng build dependencies are not pinned.
ARG BUILD_IMAGE
FROM ${BUILD_IMAGE}
USER root
ENV DEBIAN_FRONTEND=noninteractive
ENV container=docker
WORKDIR /work/kernel-packaging
COPY kernel-container.sh /usr/local/bin/opos-kernel-container
RUN /bin/bash /usr/local/bin/opos-kernel-container apt-sources > /var/log/opos-kernel-apt-sources \
 && apt-get update \
 && apt-get install -y --no-install-recommends linux-packaging-snippets \
 && rm -rf /var/lib/apt/lists/*
CMD ["/bin/bash", "/usr/local/bin/opos-kernel-container"]
DOCKERFILE_EOF
cat >"$DOCKER_CONTEXT/kernel-container.sh" <<'CONTAINER_EOF'
#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
export LC_ALL=C

record_apt_sources() {
    local source_list=/etc/apt/sources.list source_parts=/etc/apt/sources.list.d config file
    config=$(apt-config shell source_list Dir::Etc::sourcelist/f source_parts Dir::Etc::sourceparts/d)
    eval "$config"
    for file in "$source_list" "${source_parts%/}"/*.list "${source_parts%/}"/*.sources; do
        [ -f "$file" ] || continue
        printf '# %s\n' "$file"
        cat -- "$file"
        printf '\n'
    done
}

if [ "${1:-}" = apt-sources ]; then
    record_apt_sources
    exit 0
fi

set -x
rm -f debian/control
debian/rules debian/control
{
    printf '# Before installing linux-packaging-snippets\n'
    cat -- /var/log/opos-kernel-apt-sources
    printf '# Before resolving releng build dependencies\n'
    record_apt_sources
} >/work/apt-sources.txt
RELENG_HOST_ARCH=arm64 releng-build-package
dpkg-query -W -f='${db:Status-Status}\t${binary:Package}=${Version}\n' \
    | awk '$1 == "installed" {print $2}' \
    | sort >/work/installed-packages.txt
CONTAINER_EOF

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
[ -s "$BUILD_ROOT/apt-sources.txt" ] || die "build container did not report APT sources"
[ -s "$BUILD_ROOT/installed-packages.txt" ] || die "build container did not report installed packages"

# ------------------------------------------------------------- collect output ---
select_candidate() {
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

find_candidate() {
    local description=$1
    shift
    find "$@" -print0 | sort -z >"$WORK/artifact-candidates" \
        || die "cannot list $description candidates"
    select_candidate "$description" <"$WORK/artifact-candidates"
}

extract_deb() {
    local deb=$1 member
    ar t "$deb" | while IFS= read -r member; do
        case $member in
            data.tar*) printf '%s\0' "$member" ;;
        esac
    done >"$WORK/artifact-candidates" || die "cannot list archive members in $deb"
    select_candidate "data.tar in $deb" <"$WORK/artifact-candidates"
    [ -n "$candidate" ] || die "no data.tar in $deb"
    local data=$candidate tmpd
    tmpd=$(mktemp -d "$WORK/deb.XXXXXX")
    ( cd -- "$tmpd" && ar x "$deb" "$data" ) || die "ar x failed on $deb"
    deb_contents=$tmpd/x
    mkdir -p -- "$deb_contents"
    tar -xf "$tmpd/$data" -C "$deb_contents"
}

find_deb_payload() {
    local description=$1 package_pattern=$2 payload_name=$3 deb payload=
    local -a inspected=() matches=()
    shift 3
    find "$DEBS_DIR" -type f -name "$package_pattern" -print0 | sort -z >"$WORK/deb-candidates" \
        || die "cannot list $description candidates"
    while IFS= read -r -d '' deb; do
        inspected+=("$deb")
        extract_deb "$deb"
        find_candidate "$payload_name inside $deb" "$deb_contents" "$@"
        [ -n "$candidate" ] || continue
        matches+=("$deb")
        payload=$candidate
    done <"$WORK/deb-candidates"
    case ${#matches[@]} in
        0)
            if [ "${#inspected[@]}" -gt 0 ]; then
                printf '  %q\n' "${inspected[@]}" >&2
            fi
            die "no $description contains $payload_name (package pattern: $package_pattern)"
            ;;
        1)
            payload_deb=${matches[0]}
            candidate=$payload
            ;;
        *)
            printf '  %q\n' "${matches[@]}" >&2
            die "multiple $description candidates contain $payload_name"
            ;;
    esac
}

DEBS_DIR=$KERNEL_OUT/debs
mkdir -p -- "$DEBS_DIR"
find "$BUILD_ROOT" -type f -name '*.deb' -print0 | sort -z >"$WORK/collected-debs" \
    || die "cannot list debs produced by the build"
found_deb=0
while IFS= read -r -d '' deb; do
    if [ -e "$DEBS_DIR/${deb##*/}" ]; then
        while IFS= read -r -d '' other; do
            if [ "${other##*/}" = "${deb##*/}" ]; then
                printf '  %q\n' "$other" >&2
            fi
        done <"$WORK/collected-debs"
        die "multiple debs named ${deb##*/}"
    fi
    cp -a -- "$deb" "$DEBS_DIR/"
    found_deb=$((found_deb + 1))
done <"$WORK/collected-debs"
[ "$found_deb" -gt 0 ] || die "no .deb produced by the build"
info "collected $found_deb .deb file(s)"

# Image.gz: prefer the build tree, fall back to the linux-image deb.
IMAGE_GZ=$KERNEL_OUT/Image.gz
find_candidate "build tree Image.gz" "$BUILD_ROOT" -type f -path '*arch/arm64/boot/Image.gz'
if [ -n "$candidate" ]; then
    cp -- "$candidate" "$IMAGE_GZ"
else
    info "Image.gz not in the build tree; extracting from the linux-image deb"
    find_deb_payload "linux-image deb" 'linux-image-*_*.deb' image -maxdepth 2 -type f \
        \( -path '*/boot/Image.gz' -o -path '*/boot/Image.gz-*' -o -path '*/boot/vmlinuz*' \)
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
find_candidate "halium initramfs deb" "$DEBS_DIR" -type f -name 'linux-initramfs-halium-generic_*.deb'
if [ -n "$candidate" ]; then
    initrd_deb=$candidate
    extract_deb "$initrd_deb"
    find_candidate "initramfs inside $initrd_deb" "$deb_contents" -type f \
        \( -path '*boot/initrd.img*' -o -name 'initramfs*' \)
    [ -n "$candidate" ] || die "no initramfs inside $initrd_deb"
    cp -- "$candidate" "$INITRD"
    info "halium initramfs taken from $initrd_deb"
else
    info "no halium initramfs deb; extracting from the linux-bootimage deb"
    find_deb_payload "linux-bootimage deb" 'linux-bootimage*_*.deb' boot.img -type f \
        \( -name 'boot.img' -o -name 'boot.img-*' \)
    cp -- "$candidate" "$WORK/boot.img"
    # The halium ramdisk is the second image in the boot.img container; the
    # boot.img tooling lane unpacks it properly. Record it for that lane.
    cp -- "$candidate" "$KERNEL_OUT/boot.img"
    info "boot.img recorded from $payload_deb for the boot-image lane"
fi

# ------------------------------------------------------------------- record ---
RECORD=$KERNEL_OUT/kernel-record.txt
{
    printf '# OPOS kernel build record\n'
    printf 'generated_utc=%s\n' "$(utc_now)"
    printf 'host_arch=%s\n' "$(uname -m)"
    printf 'kernel_repo=%s\n' "$KERNEL_REPO"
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
    printf '\n# Installed packages after releng-build-package\n'
    cat -- "$BUILD_ROOT/installed-packages.txt"
    printf '\n# APT sources\n'
    cat -- "$BUILD_ROOT/apt-sources.txt"
    printf '\n# sha256 of every collected file\n'
    find "$KERNEL_OUT" -type f ! -name kernel-record.txt -print0 \
        | sort -z \
        | while IFS= read -r -d '' f; do
            printf '%s  %s\n' "$(sha256_of "$f")" "${f#"$KERNEL_OUT"/}"
        done
} >"$RECORD"

info "kernel artifacts in $KERNEL_OUT"
info "record written to $RECORD"
