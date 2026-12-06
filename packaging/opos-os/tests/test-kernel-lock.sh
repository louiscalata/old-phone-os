#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
KERNEL_DIR=${OPOS_TEST_KERNEL_DIR:-$SCRIPT_DIR/../kernel}
readonly PORT_DEVICE=microsoft-surfaceduo
readonly PORT_RELEASE=4.14-190-perf-microsoft-surfaceduo
REAL_GIT=$(command -v git)
TEST_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/opos-kernel-test.XXXXXX")
trap 'rm -rf -- "$TEST_ROOT"' EXIT
TEST_ROOT=$(CDPATH='' cd -- "$TEST_ROOT" && pwd -P)
mkdir -- "$TEST_ROOT/bin" "$TEST_ROOT/git-template"

cat >"$TEST_ROOT/bin/docker" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
[ "${OPOS_TEST_DOCKER_READY:-0}" = 1 ] || exit 1
case $1 in
    info|pull) ;;
    image) printf 'sha256:stub\n' ;;
    build)
        for arg; do context=$arg; done
        if [ -f "$context/kernel-container.sh" ]; then
            bash -n "$context/kernel-container.sh"
        fi
        ;;
    run)
        shift
        volume= workdir=
        while [ "$#" -gt 0 ]; do
            case $1 in
                --volume) volume=$2; shift ;;
                --workdir) workdir=$2; shift ;;
            esac
            shift
        done
        [[ $volume == *:/buildd && $workdir == /buildd/sources ]] \
            || { printf 'expected /buildd mount and /buildd/sources workdir\n' >&2; exit 1; }
        work=${volume%:/buildd}
        (
            cd -- "$work/sources"
            [ -x debian/rules ] && [ -d droidian ] \
                && [ -f droidian/common_fragments/fixture.config ] \
                || { printf 'kernel packaging or fragment missing in sources\n' >&2; exit 1; }
            [ -f tracked ] || { printf 'kernel file missing in sources\n' >&2; exit 1; }
            branch=$(git rev-parse --abbrev-ref HEAD)
            [ -n "$branch" ] && [ "$branch" != HEAD ] \
                || { printf 'kernel checkout is not on a local branch\n' >&2; exit 1; }
            git remote get-url origin >/dev/null
        )
        cp -R -- "$OPOS_TEST_ARTIFACTS/." "$work/"
        printf '%s\n' 'helper:amd64=2.3' 'linux-packaging-snippets=1.2' \
            >"$work/installed-packages.txt"
        printf '%s\n' 'deb https://example.invalid/apt stable main' \
            'URIs: https://example.invalid/deb822' >"$work/apt-sources.txt"
        ;;
    *) exit 98 ;;
esac
STUB
cat >"$TEST_ROOT/bin/git" <<'STUB'
#!/usr/bin/env bash
touch "$OPOS_TEST_GIT_CALLED"
[ "${OPOS_TEST_DOCKER_READY:-0}" = 1 ] || exit 99
exec "$OPOS_TEST_REAL_GIT" "$@"
STUB
chmod +x "$TEST_ROOT/bin/docker" "$TEST_ROOT/bin/git"
export OPOS_TEST_REAL_GIT=$REAL_GIT
export GIT_ALLOW_PROTOCOL=file GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_TEMPLATE_DIR="$TEST_ROOT/git-template"
export PATH="$TEST_ROOT/bin:$PATH"

fail() {
    printf 'FAIL %s: %s\n' "$case_name" "$*" >&2
    exit 1
}

run_build() {
    bash "$T/build-kernel.sh" "$OUTPUT" >"$T/result" 2>&1
}

expect_failure() {
    local expected=$1
    if run_build; then
        fail "build exited 0, expected refusal mentioning $expected"
    fi
    if ! grep -Fq -- "$expected" "$T/result"; then
        cat -- "$T/result" >&2
        fail "missing diagnostic: $expected"
    fi
}

expect_pin_failure() {
    expect_failure "$1"
    [ ! -e "$OPOS_TEST_GIT_CALLED" ] || fail "Git ran during pin refusal"
    [ ! -e "$OUTPUT" ] || fail "pin refusal created OUTDIR"
}

expect_build_success() {
    if ! run_build; then
        cat -- "$T/result" >&2
        fail "build returned a nonzero exit"
    fi
}

expect_output_refusal() {
    local status=0
    run_build || status=$?
    diff -qr "$T/before" "$OUTPUT" || fail "refusal modified OUTDIR"
    [ ! -e "$OPOS_TEST_GIT_CALLED" ] || fail "Git ran with a non-empty OUTDIR"
    check_output_refusal "$status"
}

check_output_refusal() {
    [ "$1" -ne 0 ] || fail "build accepted unsafe OUTDIR"
    if ! grep -Fq -- "OUTDIR '$OUTPUT'" "$T/result" \
        || ! grep -Fq 'remove the old output or choose another folder' "$T/result"; then
        cat -- "$T/result" >&2
        fail "missing OUTDIR refusal diagnostic"
    fi
}

archive_payload() {
    local archive=$1 payload=$2 members
    members=$(mktemp -d "$T/ar.XXXXXX")
    tar -cf "$members/data.tar" -C "$payload" .
    ( cd -- "$members" && ar -qSc "$archive" data.tar )
}

make_payload_deb() {
    local archive=$1 payload name
    shift
    payload=$(mktemp -d "$T/payload.XXXXXX")
    for name; do
        mkdir -p -- "$payload/${name%/*}"
        printf 'fixture %s\n' "$name" >"$payload/$name"
    done
    archive_payload "$archive" "$payload"
}

prepare_build() {
    local repo=$T/upstream sha
    local image_pkg=${1:-linux-image-1} image_file=${2:-Image.gz}
    mkdir -p -- "$repo/kernel-packaging/patches" "$repo/kernel-packaging/debian" \
        "$repo/kernel-packaging/droidian" "$T/artifacts" "$T/image/boot"
    "$REAL_GIT" -C "$repo" init -q
    printf 'unpatched\n' >"$repo/tracked"
    printf 'ignored-input\n' >"$repo/.gitignore"
    printf 'pinned kernel\n' >"$repo/version"
    printf 'exit 97\n' >"$repo/kernel-packaging/setup.sh"
    printf '#!/bin/sh\n' >"$repo/kernel-packaging/debian/rules"
    chmod +x "$repo/kernel-packaging/debian/rules"
    printf 'port config\n' >"$repo/kernel-packaging/droidian/port.config"
    if [ "$case_name" != missing-fragments ]; then
        printf 'CONFIG_FIXTURE=y\n' >"$repo/fixture.config"
    fi
    case $case_name in
        existing-debian|existing-droidian)
            mkdir -- "$repo/${case_name#existing-}"
            printf 'existing content\n' >"$repo/${case_name#existing-}/keep"
            ;;
    esac
    "$REAL_GIT" -C "$repo" add .
    "$REAL_GIT" -C "$repo" -c user.name=Fixture -c user.email=fixture@example.invalid \
        commit -qm base
    printf 'patched\n' >"$repo/tracked"
    "$REAL_GIT" -C "$repo" diff -- tracked >"$repo/kernel-packaging/patches/fixture.patch"
    "$REAL_GIT" -C "$repo" checkout -- tracked
    "$REAL_GIT" -C "$repo" add .
    "$REAL_GIT" -C "$repo" -c user.name=Fixture -c user.email=fixture@example.invalid \
        commit -qm packaging
    sha=$("$REAL_GIT" -C "$repo" rev-parse HEAD)
    printf '%s\n' "$sha" >"$T/pinned-commit"
    printf 'newer kernel\n' >"$repo/version"
    "$REAL_GIT" -C "$repo" -c user.name=Fixture -c user.email=fixture@example.invalid \
        commit -qam newer
    sed -e "s|^\([A-Z]*_REPO\)=.*|\1=file://$repo|" \
        -e "s/^\([A-Z]*_COMMIT\)=.*/\1=$sha/" \
        -e 's/^KERNEL_PATCHES=.*/KERNEL_PATCHES=fixture.patch/' \
        "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
    printf 'current kernel\n' | gzip -c >"$T/image/boot/$image_file"
    archive_payload "$T/artifacts/${image_pkg}_1_arm64.deb" "$T/image"
    export OPOS_TEST_DOCKER_READY=1 OPOS_TEST_ARTIFACTS="$T/artifacts"
}

prepare_port_build() {
    prepare_build "linux-image-$PORT_RELEASE" "Image.gz-$PORT_RELEASE"
    local package
    for package in linux-image linux-bootimage linux-headers; do
        make_payload_deb "$T/artifacts/$package-${PORT_DEVICE}_1_arm64.deb" \
            "usr/share/doc/$package-$PORT_DEVICE/copyright"
    done
    make_payload_deb "$T/artifacts/linux-headers-${PORT_RELEASE}_1_arm64.deb" \
        "usr/src/linux-headers-$PORT_RELEASE/Makefile"
    make_payload_deb "$T/artifacts/linux-bootimage-${PORT_RELEASE}_1_arm64.deb" \
        "boot/boot.img-$PORT_RELEASE" "boot/recovery.img-$PORT_RELEASE" \
        "boot/vbmeta.img-$PORT_RELEASE" "boot/init_boot.img-$PORT_RELEASE" \
        "boot/vendor_boot.img-$PORT_RELEASE"
}

expect_ambiguity() {
    local description=$1 name
    shift
    expect_failure "multiple $description"
    for name; do
        awk -v name="$name" '
            /^  / && substr($0, length($0) - length(name) + 1) == name { seen = 1 }
            END { exit !seen }
        ' "$T/result" || fail "diagnostic omitted $name"
    done
    [ ! -e "$OUTPUT/kernel/kernel-record.txt" ] || fail "ambiguous output was recorded"
    grep -F -- "multiple $description" "$T/result"
}

run_case() {
    local case_name=$1 T=$TEST_ROOT/$1 OUTPUT record tree expected_image status
    local OPOS_TEST_DOCKER_READY=0
    export OPOS_TEST_DOCKER_READY
    mkdir -- "$T"
    cp -- "$KERNEL_DIR/build-kernel.sh" "$KERNEL_DIR/kernel.lock" "$T/"
    OUTPUT=$T/a/b/out
    record=$OUTPUT/kernel/kernel-record.txt
    export OPOS_TEST_GIT_CALLED="$T/git-called"

    case $case_name in
        prerequisite)
            expect_failure "docker daemon not reachable"
            [ ! -e "$OUTPUT" ] || fail "prerequisite refusal created OUTDIR"
            [ ! -e "$OPOS_TEST_GIT_CALLED" ] || fail "Git ran before prerequisites passed"
            ;;
        duplicate-pin)
            grep '^KERNEL_COMMIT=' "$KERNEL_DIR/kernel.lock" >>"$T/kernel.lock"
            expect_pin_failure "pin KERNEL_COMMIT missing or duplicated"
            ;;
        unset-pin)
            sed 's/^KERNEL_COMMIT=.*/KERNEL_COMMIT=UNSET/' "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
            expect_pin_failure "pin KERNEL_COMMIT is empty or UNSET"
            ;;
        empty-pin)
            sed 's/^KERNEL_REPO=.*/KERNEL_REPO=/' "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
            expect_pin_failure "pin KERNEL_REPO is empty or UNSET"
            ;;
        missing-pin)
            sed '/^PORT_COMMIT=/d' "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
            expect_pin_failure "pin PORT_COMMIT missing or duplicated"
            ;;
        bad-pin-keeps-output)
            mkdir -p -- "$OUTPUT/kernel/debs" "$OUTPUT/work"
            printf 'existing deb\n' >"$OUTPUT/kernel/debs/old.deb"
            printf 'existing record\n' >"$record"
            printf 'existing work\n' >"$OUTPUT/work/old"
            cp -a -- "$OUTPUT" "$T/before"
            sed 's/^KERNEL_COMMIT=.*/KERNEL_COMMIT=bad-pin/' "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
            if run_build; then
                fail "build accepted a malformed commit pin"
            fi
            diff -r "$T/before" "$OUTPUT" || fail "bad pin modified OUTDIR"
            grep -Fq 'pin KERNEL_COMMIT must be a full commit SHA' "$T/result" \
                || fail "malformed commit pin was not diagnosed"
            [ ! -e "$OPOS_TEST_GIT_CALLED" ] || fail "Git ran during pin refusal"
            ;;
        digest-required)
            sed 's/^BUILD_IMAGE=.*/BUILD_IMAGE=example.invalid\/build:latest/' \
                "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
            expect_pin_failure "pin BUILD_IMAGE must include a SHA-256 digest"
            ;;
        help)
            bash "$T/build-kernel.sh" --help >"$T/result"
            awk 'NR == 1 { next } /^#/ { print; next } { exit }' \
                "$T/build-kernel.sh" >"$T/expected-help"
            cmp -s "$T/expected-help" "$T/result" || fail "--help did not print only the header comment"
            ;;
        nonempty-file|nonempty-dotfile|nonempty-newline|foreign-deb)
            prepare_build
            mkdir -p -- "$OUTPUT"
            case $case_name in
                nonempty-file) printf 'keep me\n' >"$OUTPUT/file" ;;
                nonempty-dotfile) printf 'keep me\n' >"$OUTPUT/.keep" ;;
                nonempty-newline) printf 'keep me\n' >"$OUTPUT/"$'\n' ;;
                foreign-deb)
                    mkdir -p -- "$OUTPUT/kernel/debs"
                    cp -- "$T/artifacts/linux-image-1_1_arm64.deb" "$OUTPUT/kernel/debs/foreign.deb"
                    ;;
            esac
            cp -a -- "$OUTPUT" "$T/before"
            expect_output_refusal
            ;;
        unlistable-outdir)
            prepare_build
            mkdir -p -- "$OUTPUT"
            chmod 300 "$OUTPUT"
            status=0
            run_build || status=$?
            chmod 700 "$OUTPUT"
            [ -z "$(ls -A -- "$OUTPUT")" ] || fail "refusal modified unlistable OUTDIR"
            [ ! -e "$OPOS_TEST_GIT_CALLED" ] || fail "Git ran with an unlistable OUTDIR"
            check_output_refusal "$status"
            ;;
        source-symlink)
            prepare_build
            mkdir -p -- "$OUTPUT" "$T/other-sources"
            tree=$T/other-sources/surface-duo-oss-kernel.msm-4.14
            "$REAL_GIT" clone -q -- "$T/upstream" "$tree"
            "$REAL_GIT" -C "$tree" remote set-url origin "$T/owner-origin"
            "$REAL_GIT" -C "$tree" config --local fixture.owner-setting keep
            printf 'local changes\n' >"$tree/tracked"
            printf 'untracked work\n' >"$tree/untracked"
            ln -s "$T/other-sources" "$OUTPUT/src"
            cp -a -- "$tree" "$T/checkout-before"
            status=0
            run_build || status=$?
            diff -qr "$T/checkout-before" "$tree" || fail "refusal modified the owner's checkout"
            [ "$(readlink "$OUTPUT/src")" = "$T/other-sources" ] || fail "refusal modified the src symlink"
            [ "$(ls -A -- "$OUTPUT")" = src ] || fail "refusal added entries to OUTDIR"
            [ ! -e "$OPOS_TEST_GIT_CALLED" ] || fail "Git followed the src symlink"
            check_output_refusal "$status"
            ;;
        empty-outdir|missing-outdir|pinned-commit|patch-applied)
            prepare_port_build
            if [ "$case_name" = empty-outdir ]; then
                mkdir -p -- "$OUTPUT"
            fi
            expect_build_success
            [ -s "$record" ] || fail "build did not record its outputs"
            tree=$OUTPUT/work/build/sources
            case $case_name in
                pinned-commit)
                    [ "$("$REAL_GIT" -C "$T/upstream" rev-parse HEAD)" != "$(cat "$T/pinned-commit")" ] \
                        || fail "the upstream fixture did not advance"
                    [ "$("$REAL_GIT" -C "$tree" rev-parse HEAD)" = "$(cat "$T/pinned-commit")" ] \
                        || fail "build checkout did not use the pinned commit"
                    printf 'pinned kernel\n' >"$T/expected-version"
                    cmp -s "$T/expected-version" "$tree/version" || fail "build used newer upstream content"
                    ;;
                patch-applied)
                    printf 'patched\n' >"$T/expected-tracked"
                    cmp -s "$T/expected-tracked" "$tree/tracked" || fail "patch did not reach the build checkout"
                    ;;
            esac
            ;;
        existing-debian|existing-droidian)
            prepare_build
            expect_failure "kernel source already has ${case_name#existing-}"
            ;;
        missing-fragments)
            prepare_build
            expect_failure 'no fragment *.config files'
            ;;
        image-size-limit)
            prepare_port_build
            sed 's/^MAX_IMAGE_GZ_BYTES=.*/MAX_IMAGE_GZ_BYTES=1/' "$T/kernel.lock" >"$T/small-limit"
            mv -- "$T/small-limit" "$T/kernel.lock"
            expect_failure 'decompressed kernel image is 15 bytes, limit is 1'
            [ ! -e "$record" ] || fail "oversize output was recorded"
            ;;
        port-packages|port-packages-fallback)
            prepare_port_build
            expected_image=$T/image/boot/Image.gz-$PORT_RELEASE
            if [ "$case_name" = port-packages ]; then
                mkdir -p -- "$T/artifacts/sources/arch/arm64/boot"
                expected_image=$T/artifacts/sources/arch/arm64/boot/Image.gz
                printf 'build tree kernel\n' | gzip -c >"$expected_image"
            fi
            printf 'fixture boot/boot.img-%s\n' "$PORT_RELEASE" >"$T/expected-boot.img"
            expect_build_success
            cmp -s "$T/expected-boot.img" "$OUTPUT/kernel/boot.img" || fail "wrong boot.img bytes"
            cmp -s "$expected_image" "$OUTPUT/kernel/Image.gz" || fail "wrong Image.gz bytes"
            ;;
        two-boot-debs|no-boot-payload)
            prepare_build
            make_payload_deb "$T/artifacts/linux-bootimage-${PORT_DEVICE}_1_arm64.deb" \
                "usr/share/doc/linux-bootimage-$PORT_DEVICE/copyright"
            if [ "$case_name" = two-boot-debs ]; then
                make_payload_deb "$T/artifacts/linux-bootimage-${PORT_RELEASE}_1_arm64.deb" \
                    "boot/boot.img-$PORT_RELEASE"
                make_payload_deb "$T/artifacts/linux-bootimage-other_1_arm64.deb" boot/boot.img
                expect_ambiguity "linux-bootimage deb" \
                    "linux-bootimage-${PORT_RELEASE}_1_arm64.deb" linux-bootimage-other_1_arm64.deb
                if grep -Fq "linux-bootimage-${PORT_DEVICE}_1_arm64.deb" "$T/result"; then
                    fail "metapackage was listed as holding boot.img"
                fi
            else
                expect_failure "no linux-bootimage deb contains boot.img"
                grep -Fq "linux-bootimage-${PORT_DEVICE}_1_arm64.deb" "$T/result" \
                    || fail "diagnostic omitted the inspected metapackage"
            fi
            ;;
        apt-record)
            prepare_build
            make_payload_deb "$T/artifacts/linux-bootimage_1_arm64.deb" boot/boot.img
            expect_build_success
            for line in 'linux-packaging-snippets=1.2' 'helper:amd64=2.3' \
                'deb https://example.invalid/apt stable main' 'URIs: https://example.invalid/deb822'; do
                grep -Fxq -- "$line" "$record" || fail "record omitted $line"
            done
            grep -Fq 'releng build dependencies are not pinned' "$OUTPUT/work/docker-ctx/Dockerfile.build" \
                || fail "Dockerfile omitted the unpinned APT inputs comment"
            ;;
        boot-with-initramfs-deb)
            prepare_port_build
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" boot/initrd.img
            expect_build_success
            [ -s "$OUTPUT/kernel/boot.img" ] || fail "build did not extract boot.img"
            [ ! -e "$OUTPUT/kernel/initramfs-halium.img" ] || fail "build extracted a standalone initramfs"
            ;;
        multiple-boot)
            prepare_build
            make_payload_deb "$T/artifacts/linux-bootimage_1_arm64.deb" \
                boot/boot.img "boot/boot.img-$PORT_RELEASE"
            expect_ambiguity "boot.img inside" boot/boot.img "boot/boot.img-$PORT_RELEASE"
            ;;
        multiple-debs)
            prepare_build
            archive_payload "$T/artifacts/linux-image-2_2_arm64.deb" "$T/image"
            make_payload_deb "$T/artifacts/linux-bootimage_1_arm64.deb" boot/boot.img
            expect_ambiguity "linux-image deb" linux-image-1_1_arm64.deb linux-image-2_2_arm64.deb
            ;;
        duplicate-deb-name)
            prepare_build
            mkdir -- "$T/artifacts/another"
            cp -- "$T/artifacts/linux-image-1_1_arm64.deb" "$T/artifacts/another/"
            make_payload_deb "$T/artifacts/linux-bootimage_1_arm64.deb" boot/boot.img
            expect_ambiguity "debs named linux-image-1_1_arm64.deb" \
                build/linux-image-1_1_arm64.deb another/linux-image-1_1_arm64.deb
            ;;
        multiple-data)
            prepare_build
            make_payload_deb "$T/artifacts/linux-bootimage_1_arm64.deb" boot/boot.img
            tar -czf "$T/data.tar.gz" -C "$T/image" .
            ( cd -- "$T" && ar -qS "$T/artifacts/linux-image-1_1_arm64.deb" data.tar.gz )
            expect_ambiguity "data.tar in" data.tar data.tar.gz
            ;;
        *) fail "unknown test case" ;;
    esac
    printf 'PASS %s\n' "$case_name"
}

if [ "$#" -eq 0 ]; then
    set -- prerequisite duplicate-pin unset-pin empty-pin missing-pin bad-pin-keeps-output \
        digest-required help nonempty-file nonempty-dotfile nonempty-newline foreign-deb \
        unlistable-outdir source-symlink empty-outdir missing-outdir pinned-commit patch-applied \
        existing-debian existing-droidian missing-fragments image-size-limit \
        port-packages port-packages-fallback two-boot-debs no-boot-payload apt-record \
        boot-with-initramfs-deb multiple-boot multiple-debs duplicate-deb-name multiple-data
fi
for test_case; do
    run_case "$test_case"
done
printf 'Passed %s kernel lock cases\n' "$#"
