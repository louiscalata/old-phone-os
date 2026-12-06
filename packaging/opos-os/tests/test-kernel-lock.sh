#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
KERNEL_DIR=${OPOS_TEST_KERNEL_DIR:-$SCRIPT_DIR/../kernel}
readonly PORT_DEVICE=microsoft-surfaceduo
readonly PORT_RELEASE=4.14-190-perf-microsoft-surfaceduo
REAL_GIT=$(command -v git)
REAL_RM=$(command -v rm)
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
        while [ "$1" != --volume ]; do shift; done
        work=${2%:/work}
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
cat >"$TEST_ROOT/bin/rm" <<'STUB'
#!/usr/bin/env bash
for arg; do
    if [ -n "${OPOS_TEST_BLOCKED_WORK:-}" ] && [ "$arg" = "$OPOS_TEST_BLOCKED_WORK" ]; then
        printf 'rm stub: permission denied: %s\n' "$arg" >&2
        exit 1
    fi
done
exec "$OPOS_TEST_REAL_RM" "$@"
STUB
chmod +x "$TEST_ROOT/bin/docker" "$TEST_ROOT/bin/git" "$TEST_ROOT/bin/rm"
export OPOS_TEST_REAL_GIT=$REAL_GIT OPOS_TEST_REAL_RM=$REAL_RM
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
    mkdir -p -- "$repo/kernel-packaging/patches" "$T/artifacts" "$T/image/boot"
    "$REAL_GIT" -C "$repo" init -q
    printf 'unpatched\n' >"$repo/tracked"
    printf 'ignored-input\n' >"$repo/.gitignore"
    printf '# fixture\n' >"$repo/kernel-packaging/setup.sh"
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
    local case_name=$1 T=$TEST_ROOT/$1 OUTPUT record tree expected_image unexpected
    local OPOS_TEST_DOCKER_READY=0 OPOS_TEST_BLOCKED_WORK=
    export OPOS_TEST_DOCKER_READY OPOS_TEST_BLOCKED_WORK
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
        work-cleanup)
            prepare_build
            mkdir -p -- "$OUTPUT/work" "$OUTPUT/kernel"
            touch "$OUTPUT/kernel/boot.img"
            export OPOS_TEST_BLOCKED_WORK="$OUTPUT/work"
            expect_failure "cannot clear $OUTPUT/work"
            grep -Fq 'check ownership and permissions' "$T/result" || fail "missing cleanup guidance"
            [ -f "$OUTPUT/kernel/boot.img" ] || fail "cleanup failure removed previous artifacts"
            [ ! -e "$OPOS_TEST_GIT_CALLED" ] || fail "Git ran after cleanup failure"
            ;;
        stale-deb)
            prepare_build
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" boot/initrd.img
            mkdir -p -- "$OUTPUT/kernel/debs" "$T/stale/boot"
            printf 'stale kernel\n' | gzip -c >"$T/stale/boot/Image.gz"
            archive_payload "$OUTPUT/kernel/debs/linux-image-9_9_arm64.deb" "$T/stale"
            expect_build_success
            cmp -s "$T/image/boot/Image.gz" "$OUTPUT/kernel/Image.gz" || fail "unpacked the stale deb"
            [ ! -e "$OUTPUT/kernel/debs/linux-image-9_9_arm64.deb" ] || fail "stale deb survived"
            if grep -Fq 'linux-image-9_9_arm64.deb' "$record"; then fail "record included the stale deb"; fi
            ;;
        stale-boot)
            prepare_build
            make_payload_deb "$T/artifacts/linux-bootimage_1_arm64.deb" boot/boot.img
            expect_build_success
            [ -f "$OUTPUT/kernel/boot.img" ] || fail "first run did not produce boot.img"
            rm -- "$T/artifacts/linux-bootimage_1_arm64.deb"
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" boot/initrd.img
            expect_build_success
            [ ! -e "$OUTPUT/kernel/boot.img" ] || fail "leftover boot.img survived"
            if grep -Fq 'boot.img' "$record"; then fail "record included leftover boot.img"; fi
            ;;
        port-packages|port-packages-fallback)
            prepare_port_build
            expected_image=$T/image/boot/Image.gz-$PORT_RELEASE
            if [ "$case_name" = port-packages ]; then
                mkdir -p -- "$T/artifacts/kernel/arch/arm64/boot"
                expected_image=$T/artifacts/kernel/arch/arm64/boot/Image.gz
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
        unexpected-kernel-file|unexpected-debs-file|kernel-symlink)
            prepare_build
            make_payload_deb "$T/artifacts/linux-bootimage_1_arm64.deb" boot/boot.img
            mkdir -p -- "$OUTPUT/kernel/debs" "$OUTPUT/work"
            printf 'old work\n' >"$OUTPUT/work/old"
            printf 'old boot\n' >"$OUTPUT/kernel/boot.img"
            printf 'old deb\n' >"$OUTPUT/kernel/debs/old.deb"
            case $case_name in
                unexpected-kernel-file) unexpected=$OUTPUT/kernel/build-kernel.sh ;;
                unexpected-debs-file) unexpected=$OUTPUT/kernel/debs/.keep ;;
                kernel-symlink)
                    mv -- "$OUTPUT/kernel" "$T/other-kernel"
                    cp -a -- "$T/other-kernel" "$T/other-before"
                    ln -s "$T/other-kernel" "$OUTPUT/kernel"
                    unexpected=$OUTPUT/kernel
                    ;;
            esac
            if [ "$case_name" != kernel-symlink ]; then
                printf 'keep me\n' >"$unexpected"
            fi
            cp -a -- "$OUTPUT" "$T/before"
            if run_build; then
                diff -r "$T/before" "$OUTPUT" >&2 || :
                fail "build accepted unexpected entry ${unexpected#"$OUTPUT"/}"
            fi
            diff -r "$T/before" "$OUTPUT" || fail "refusal modified OUTDIR"
            if [ "$case_name" = kernel-symlink ]; then
                [ -L "$OUTPUT/kernel" ] || fail "refusal replaced the kernel symlink"
                diff -r "$T/other-before" "$T/other-kernel" || fail "refusal modified symlink target"
            fi
            grep -Fq -- "$unexpected" "$T/result" || fail "diagnostic omitted $unexpected"
            [ ! -e "$OPOS_TEST_GIT_CALLED" ] || fail "Git ran after unsafe output was found"
            ;;
        dirty-source)
            prepare_build
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" boot/initrd.img
            expect_build_success
            for tree in "$OUTPUT/src/"*; do
                touch "$tree/untracked-input" "$tree/ignored-input"
            done
            # Plant both files in the port subtree that is copied into the build.
            tree=$OUTPUT/src/surfaceduo-droidian/kernel-packaging
            touch "$tree/untracked-input" "$tree/ignored-input"
            expect_build_success
            for tree in "$OUTPUT/work/build/"*/; do
                if [ -e "${tree}untracked-input" ] || [ -e "${tree}ignored-input" ]; then
                    fail "untracked or ignored input reached ${tree#"$OUTPUT/"}"
                fi
            done
            for tree in "$OUTPUT/src/"*; do
                [ -z "$("$REAL_GIT" -C "$tree" status --porcelain --ignored)" ] \
                    || fail "reused source tree is dirty"
            done
            ;;
        apt-record)
            prepare_build
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" boot/initrd.img
            expect_build_success
            for line in 'linux-packaging-snippets=1.2' 'helper:amd64=2.3' \
                'deb https://example.invalid/apt stable main' 'URIs: https://example.invalid/deb822'; do
                grep -Fxq -- "$line" "$record" || fail "record omitted $line"
            done
            grep -Fq 'releng build dependencies are not pinned' "$OUTPUT/work/docker-ctx/Dockerfile.build" \
                || fail "Dockerfile omitted the unpinned APT inputs comment"
            ;;
        multiple-initramfs)
            prepare_build
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" \
                boot/initrd.img-1 boot/initrd.img-2
            expect_ambiguity "initramfs inside" initrd.img-1 initrd.img-2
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
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" boot/initrd.img
            expect_ambiguity "linux-image deb" linux-image-1_1_arm64.deb linux-image-2_2_arm64.deb
            ;;
        duplicate-deb-name)
            prepare_build
            mkdir -- "$T/artifacts/another"
            cp -- "$T/artifacts/linux-image-1_1_arm64.deb" "$T/artifacts/another/"
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" boot/initrd.img
            expect_ambiguity "debs named linux-image-1_1_arm64.deb" \
                build/linux-image-1_1_arm64.deb another/linux-image-1_1_arm64.deb
            ;;
        multiple-data)
            prepare_build
            make_payload_deb "$T/artifacts/linux-initramfs-halium-generic_1_arm64.deb" boot/initrd.img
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
        work-cleanup stale-deb stale-boot port-packages port-packages-fallback two-boot-debs \
        no-boot-payload unexpected-kernel-file unexpected-debs-file kernel-symlink \
        dirty-source apt-record multiple-initramfs multiple-boot \
        multiple-debs duplicate-deb-name multiple-data
fi
for test_case; do
    run_case "$test_case"
done
printf 'Passed %s kernel lock cases\n' "$#"
