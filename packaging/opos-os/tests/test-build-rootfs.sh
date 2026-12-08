#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later

set -euo pipefail

die() { printf 'test-build-rootfs: %s\n' "$*" >&2; exit 1; }

LANE="$(cd -- "$(dirname -- "$0")/.." && pwd -P)"
TMP_RAW="$(mktemp -d)"
trap 'rm -rf -- "$TMP_RAW"' EXIT
TMP="$(cd -- "$TMP_RAW" && pwd -P)"
cp -R -- "$LANE" "$TMP/opos-os"
cd -- "$TMP"
export GIT_CEILING_DIRECTORIES="$TMP"

BUILD="$TMP/opos-os/build"
LOCK="$BUILD/inputs.lock"
cp -- "$LOCK" "$TMP/original.lock"
STUBS="$TMP/bin"
mkdir -- "$STUBS"
REAL_SHA256SUM="$(command -v sha256sum || true)"
REAL_CAT="$(command -v cat)"
export REAL_SHA256SUM REAL_CAT

cat > "$STUBS/id" <<'STUB'
#!/usr/bin/env bash
[ "$#" -eq 1 ] && [ "$1" = -u ] || exit 1
printf 'called\n' >> "$ID_CALLS"
printf '0\n'
STUB

printf '#!/usr/bin/env bash\nexit 0\n' > "$STUBS/dpkg-query"
cat > "$STUBS/mkfs.ext4" <<'STUB'
#!/usr/bin/env bash
if [ "${MKFS_FAIL:-0}" = 1 ]; then
    printf 'failed image fixture\n' > "${!#}"
    printf 'mkfs fixture failed\n' >&2
    exit 1
fi
STUB

cat > "$STUBS/dpkg-deb" <<'STUB'
#!/usr/bin/env bash
set -eu
[ "$#" -eq 3 ] && [ "$1" = -x ] || exit 1
mkdir -p "$3/usr/share/archive-keyrings"
member="$3/usr/share/archive-keyrings/droidian.gpg"
printf '\003\004' > "$3/usr/share/archive-keyrings/hybris-mobian.gpg"
case "${KEYRING_MODE:-pinned}" in
    pinned) printf '\001\002' > "$member" ;;
    missing) ;;
    mismatch) printf 'wrong keyring\n' > "$member" ;;
    symlink)
        printf '\001\002' > "$3/fixture.gpg"
        ln -s "$3/fixture.gpg" "$member"
        ;;
    directory) mkdir "$member" ;;
    *) exit 1 ;;
esac
STUB

cat > "$STUBS/sha256sum" <<'STUB'
#!/usr/bin/env bash
if [ -n "$REAL_SHA256SUM" ]; then
    exec "$REAL_SHA256SUM" "$@"
fi
exec shasum -a 256 "$@"
STUB

cat > "$STUBS/curl" <<'STUB'
#!/usr/bin/env bash
set -eu
printf 'called\n' >> "$CURL_CALLS"
output= url=
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o) output="$2"; shift ;;
        http://*|https://*) url="$1"; printf '%s\n' "$url" >> "$CURL_LOG" ;;
    esac
    shift
done
case "$url" in
    */InRelease) printf 'Droidian index fixture\n' > "$output" ;;
    */Packages) cp -- "$PACKAGES_FIXTURE" "$output" ;;
    *.deb) cp -- "$KEYRING_FIXTURE" "$output" ;;
    *) exit 1 ;;
esac
if [ -n "${MUTATE_BINARY_AFTER_STAGING:-}" ]; then
    printf 'changed after staging\n' > "$MUTATE_BINARY_AFTER_STAGING"
fi
STUB

cat > "$STUBS/mmdebstrap" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
printf 'called\n' >> "$MMDEBSTRAP_CALLS"
if [ "$1" = --version ]; then
    printf 'mmdebstrap test stub\n'
else
    printf '%s\n' "$@" > "$MMDEBSTRAP_ARGS"
    root= extract_hook= customize_hook=
    for arg in "$@"; do
        case "$arg" in
            --extract-hook=*) extract_hook="${arg#*=}" ;;
            --customize-hook=*) customize_hook="${arg#*=}" ;;
            /*/rootfs) root="$arg" ;;
        esac
    done
    [ -d "$root" ] && [ -x "$customize_hook" ] || exit 1
    lists="$root/var/lib/apt/lists"
    mkdir -p "$lists"
    printf 'Debian fixture\n' > "$lists/snapshot.debian.org_archive_debian_20261203T000000Z_dists_trixie_InRelease"
    droidian="$lists/production.repo.droidian.org_dists_trixie_InRelease"
    case "${APT_LIST_MODE:-match}" in
        match) printf 'Droidian index fixture\n' > "$droidian" ;;
        mismatch) printf 'Changed Droidian index fixture\n' > "$droidian" ;;
        missing) ;;
        ambiguous)
            printf 'Droidian index fixture\n' > "$droidian"
            cp "$droidian" "$lists/other.example_dists_trixie_InRelease"
            ;;
        *) exit 1 ;;
    esac
    if [ -n "$extract_hook" ]; then
        "$extract_hook" "$root"
    fi
    : > "$root/packages-installed"
    if [ "${BUILD_PRODUCTS:-0}" = 1 ]; then
        mkdir -p "$root/var/lib/dpkg" "$root/usr/bin" "$root/usr/libexec" "$root/usr/share/applications"
        : > "$root/var/lib/dpkg/status"
        for arg in "$@"; do
            case "$arg" in
                --include=*)
                    entry="${arg#--include=}"
                    version=1
                    [[ "$entry" != *=* ]] || version="${entry#*=}"
                    printf 'Package: %s\nStatus: install ok installed\nVersion: %s\n\n' \
                        "${entry%%=*}" "$version" >> "$root/var/lib/dpkg/status"
                    ;;
            esac
        done
    fi
    if [ "${APT_LIST_AFTER_INSTALL:-match}" = mismatch ]; then
        printf 'Changed Droidian index fixture\n' > "$droidian"
    fi
    if [ "${ROOTFS_EXISTING_DIRS:-0}" = 1 ]; then
        mkdir -p "$root/etc/opos" "$root/etc/systemd/system/opos.target.wants"
        chmod 0700 "$root/etc" "$root/etc/opos" "$root/etc/systemd/system/opos.target.wants"
        chmod 0710 "$root/etc/systemd"
        chmod 0750 "$root/etc/systemd/system"
        printf 'old manifest\n' > "$root/etc/opos/image.json"
        chmod 0600 "$root/etc/opos/image.json"
    fi
    case "${ROOTFS_LINK_CASE:-none}" in
        leaves)
            mkdir -p "$root/etc/opos" "$root/usr/lib"
            for leaf in etc/motd etc/opos/image.json usr/lib/os-release etc/os-release; do
                ln -s "$ROOTFS_SENTINELS/${leaf##*/}" "$root/$leaf"
            done
            ;;
        none) ;;
        *)
            mkdir -p "$root/$(dirname "$ROOTFS_LINK_CASE")"
            ln -s "$ROOTFS_SENTINELS" "$root/$ROOTFS_LINK_CASE"
            ;;
    esac
    "$customize_hook" "$root"
    rm -rf -- "$lists"
fi
STUB

cat > "$STUBS/cat" <<'STUB'
#!/usr/bin/env bash
if [ "$#" -eq 1 ] && [ "$1" = /proc/self/mountinfo ]; then
    printf '1 0 0:1 / / rw - tmpfs none rw\n'
    if [ -n "${REPORTED_MOUNT:-}" ]; then
        printf '2 1 0:2 / %s rw - tmpfs none rw\n' "${REPORTED_MOUNT// /\\040}"
    fi
else
    exec "$REAL_CAT" "$@"
fi
STUB

cat > "$STUBS/mount" <<'STUB'
#!/usr/bin/env bash
printf '/dev/disk1 on / (apfs, local)\n'
if [ -n "${REPORTED_MOUNT:-}" ]; then
    printf 'fixture on %s (apfs, local)\n' "$REPORTED_MOUNT"
fi
STUB

cat > "$STUBS/chroot" <<'STUB'
#!/bin/sh
printf 'systemd\t%s\tarm64\n' "${STUB_PACKAGE_VERSION:-1}"
STUB

cat > "$STUBS/du" <<'STUB'
#!/bin/sh
printf '1024\tfixture\n'
STUB

cat > "$STUBS/truncate" <<'STUB'
#!/bin/sh
[ "$#" -eq 3 ] && [ "$1" = -s ] || exit 1
printf 'image fixture\n' > "$3"
STUB

cat > "$STUBS/chown" <<'STUB'
#!/bin/sh
printf '%s\n' "$*" >> "$CHOWN_LOG"
STUB

chmod +x "$STUBS"/*
export PATH="$STUBS:$PATH" SOURCE_DATE_EPOCH=1
export OPOS_DEBIAN_KEYRING="$TMP/debian.gpg"
export CURL_LOG="$TMP/curl.log" MMDEBSTRAP_CALLS="$TMP/mmdebstrap.calls"
export CURL_CALLS="$TMP/curl.calls" ID_CALLS="$TMP/id.calls"
export MMDEBSTRAP_ARGS="$TMP/mmdebstrap.args"
export CHOWN_LOG="$TMP/chown.log"
export KEYRING_FIXTURE="$TMP/keyring.deb" PACKAGES_FIXTURE="$TMP/Packages"
: > "$PACKAGES_FIXTURE"
unset OPOS_DEBIAN_SNAPSHOT OPOS_ROOTFS_HEADROOM_MIB
DROIDIAN_KEYRING="$TMP/droidian.gpg"
printf '\001\002' > "$DROIDIAN_KEYRING"
printf '%s\n' '-----BEGIN PGP PUBLIC KEY BLOCK-----' 'fixture' '-----END PGP PUBLIC KEY BLOCK-----' > "$OPOS_DEBIAN_KEYRING"

run_case() {
    local name="$1" drift="$2" message="$3" status=0
    shift 3
    rm -f -- "$MMDEBSTRAP_CALLS" "$MMDEBSTRAP_ARGS" "$CURL_LOG" "$CURL_CALLS"
    OPOS_ALLOW_REPO_DRIFT="$drift" bash "$BUILD/build-rootfs.sh" "$TMP/$name" "$@" \
        > "$TMP/$name.log" 2>&1 || status=$?
    if [ "$status" -ne 1 ] || ! grep -Fq -- "$message" "$TMP/$name.log"; then
        cat "$TMP/$name.log" >&2
        die "$name returned $status (expected exit 1 and message: $message)"
    fi
}

run_raw_case() {
    local name="$1" drift="$2" message="$3" cwd="$4" status=0
    shift 4
    rm -f -- "$MMDEBSTRAP_CALLS" "$MMDEBSTRAP_ARGS" "$CURL_LOG" "$CURL_CALLS"
    (
        cd -- "$cwd" &&
            OPOS_ALLOW_REPO_DRIFT="$drift" bash "$BUILD/build-rootfs.sh" "$@"
    ) > "$TMP/$name.log" 2>&1 || status=$?
    if [ "$status" -ne 1 ] || ! grep -Fq -- "$message" "$TMP/$name.log"; then
        cat "$TMP/$name.log" >&2
        die "$name returned $status (expected exit 1 and message: $message)"
    fi
}

set_lock_values() {
    awk '
        FNR == NR {
            key = substr($0, 1, index($0, "=") - 1)
            values[key] = $0
            next
        }
        {
            key = substr($0, 1, index($0, "=") - 1)
            print (key in values ? values[key] : $0)
        }
    ' "$TMP/lock-overrides" "$TMP/original.lock" > "$LOCK"
}

set_lock_value() {
    printf '%s=%s\n' "$1" "$2" > "$TMP/lock-overrides"
    set_lock_values
}

assert_refused_before_network() {
    [ ! -e "$MMDEBSTRAP_CALLS" ] || die "$1: mmdebstrap ran"
    [ ! -e "$CURL_CALLS" ] || die "$1: curl ran"
    [ ! -s "$CURL_LOG" ] || die "$1: curl logged a URL"
}

check_keyrings() {
    local workdir="$1" debian_source="$2" droidian_source="$3" droidian_extension="${4:-gpg}"
    local directory="$workdir/archive-keyrings"
    [ "$(grep '^--keyring=' "$MMDEBSTRAP_ARGS")" = "--keyring=$directory" ] || die 'expected one keyring directory'
    python3 -I - "$workdir" "$debian_source" "$droidian_source" "$droidian_extension" <<'PY'
from hashlib import sha256
from pathlib import Path
import stat
import sys

work, debian, droidian = map(Path, sys.argv[1:4])
directory = work / "archive-keyrings"
expected = {
    "debian-archive-keyring.asc": debian,
    f"droidian-archive-keyring.{sys.argv[4]}": droidian,
}
for path in (work, directory):
    if stat.S_IMODE(path.lstat().st_mode) != 0o755 or path.is_symlink():
        sys.exit(f"{path}: expected a directory with mode 0755")
if {path.name for path in directory.iterdir()} != expected.keys():
    sys.exit(f"{directory}: unexpected keyring contents")
for name, source in expected.items():
    path = directory / name
    mode = path.lstat().st_mode
    if not stat.S_ISREG(mode) or stat.S_IMODE(mode) != 0o644:
        sys.exit(f"{path}: expected a regular file with mode 0644")
    if sha256(path.read_bytes()).digest() != sha256(source.read_bytes()).digest():
        sys.exit(f"{path}: keyring checksum differs from the source")
PY
}

check_mmdebstrap_run() {
    local name="$1" snapshot debian_suite droidian_url droidian_suite

    grep -Fq -- 'DRIFT allowed by OPOS_ALLOW_REPO_DRIFT=1' "$TMP/$name.log" || die "$name: drift was not reported"
    [ -f "$MMDEBSTRAP_CALLS" ] || die "$name: mmdebstrap did not run"
    check_keyrings "$TMP/$name/.build" "$OPOS_DEBIAN_KEYRING" "$DROIDIAN_KEYRING"

    snapshot="$(sed -n 's/^DEBIAN_SNAPSHOT=//p' "$LOCK")"
    debian_suite="$(sed -n 's/^DEBIAN_SUITE=//p' "$LOCK")"
    droidian_url="$(sed -n 's/^DROIDIAN_URL=//p' "$LOCK")"
    droidian_suite="$(sed -n 's/^DROIDIAN_SUITE=//p' "$LOCK")"
    [[ "$droidian_url" == https://* ]] || die "$name: fixture must use an https:// Droidian URL"
    grep -Fxq "deb http://snapshot.debian.org/archive/debian/$snapshot/ $debian_suite main" \
        "$MMDEBSTRAP_ARGS" || die "$name: Debian snapshot source missing"
    grep -Fxq "deb $droidian_url $droidian_suite main" "$MMDEBSTRAP_ARGS" \
        || die "$name: Droidian HTTPS source missing"
    grep -Fxq "$droidian_url/dists/$droidian_suite/InRelease" "$CURL_LOG" \
        || die "$name: Droidian InRelease URL missing"
}

# Every lock reset uses the fixture member's bytes, not the production member hash.
member_sha=$(sha256sum "$DROIDIAN_KEYRING" | awk '{print $1}')
set_lock_value DROIDIAN_ARCHIVE_KEYRING_MEMBER_SHA256 "$member_sha"
cp -- "$LOCK" "$TMP/original.lock"
run_case drift 1 'verify-rootfs.sh failed for' --keyring "$DROIDIAN_KEYRING"
check_mmdebstrap_run drift

# Plain names and exact pins are separate, quoted mmdebstrap arguments.
phoc_pin='phoc=0.31.0-1+droidian2+z1+git20230909202503.ebd4822.next.production'
grep -Fxq -- '--include=systemd' "$MMDEBSTRAP_ARGS" || die 'plain package argument missing'
grep -Fxq -- "--include=$phoc_pin" "$MMDEBSTRAP_ARGS" || die 'Droidian phoc pin argument missing'
grep -Fxq "package_pin=$phoc_pin" "$TMP/drift/.build/build-record.txt" || die 'phoc pin record missing'
while IFS= read -r pin; do
    [[ "$pin" == *=* && "$pin" != \#* ]] || continue
    grep -Fxq -- "--include=$pin" "$MMDEBSTRAP_ARGS" || die "pin argument missing: $pin"
    grep -Fxq "package_pin=$pin" "$TMP/drift/.build/build-record.txt" || die "pin record missing: $pin"
done < "$BUILD/packages.txt"
[ "$(grep -c '^package_pin=' "$TMP/drift/.build/build-record.txt")" -eq 8 ] \
    || die 'expected exactly eight package pins in build record'

cp "$BUILD/packages.txt" "$TMP/original.packages"
for denied in phosh phosh-extra waydroid; do
    printf '%s=1.0\n' "$denied" > "$BUILD/packages.txt"
    run_case "denied-$denied" 0 "package $denied matches denylist pattern" --keyring "$DROIDIAN_KEYRING"
    assert_refused_before_network "denied-$denied"
done
# shellcheck disable=SC2016 # Shell syntax is literal invalid input, never evaluated.
for version in '' '1 2' $'1\t2' '1;true' '$(true)' '`true`' '1/2' '1=2' '1*'; do
    printf 'phoc=%s\n' "$version" > "$BUILD/packages.txt"
    run_case invalid-package-version 0 'invalid package version for phoc' --keyring "$DROIDIAN_KEYRING"
    assert_refused_before_network invalid-package-version
done
for name in 'pho c' 'Phoc' '-phoc' 'phoc/other'; do
    printf '%s=1\n' "$name" > "$BUILD/packages.txt"
    run_case invalid-package-name 0 'invalid package name' --keyring "$DROIDIAN_KEYRING"
    assert_refused_before_network invalid-package-name
done
for entries in $'phoc\nphoc' $'phoc\nphoc=1' $'phoc=1\nphoc' $'phoc=1\nphoc=2'; do
    printf '%s\n' "$entries" > "$BUILD/packages.txt"
    run_case duplicate-package 0 'duplicate package name: phoc' --keyring "$DROIDIAN_KEYRING"
    assert_refused_before_network duplicate-package
done
cp "$TMP/original.packages" "$BUILD/packages.txt"
printf 'PASS: package arguments and pin records are exact; denied names, malformed versions and duplicates are refused\n'

mkdir -- "$TMP/links"
ln -s ../droidian.gpg "$TMP/links/key-link.gpg"
run_case keyring-symlink 1 'verify-rootfs.sh failed for' --keyring "$TMP/links/key-link.gpg"
check_mmdebstrap_run keyring-symlink

mkdir -- "$TMP/help-cwd"
run_raw_case dashdash-help-outdir 1 'verify-rootfs.sh failed for' "$TMP/help-cwd" --keyring "$DROIDIAN_KEYRING" -- --help
[ -d "$TMP/help-cwd/--help" ] || die 'dashdash-help-outdir: the output directory --help was not created'
[ -f "$MMDEBSTRAP_CALLS" ] || die 'dashdash-help-outdir: mmdebstrap did not run'

zero_sha=$(printf '%064d' 0)
set_lock_value DROIDIAN_INRELEASE_SHA256 "$zero_sha"
run_case mismatch 0 'Droidian InRelease sha256 mismatch' --keyring "$DROIDIAN_KEYRING"
[ ! -e "$MMDEBSTRAP_CALLS" ] || die 'mismatch: mmdebstrap ran'

set_lock_value DROIDIAN_INRELEASE_SHA256 REPLACE-WITH-...
run_case placeholder-inrelease 1 'DROIDIAN_INRELEASE_SHA256 pin in inputs.lock is not measured' --keyring "$DROIDIAN_KEYRING"
assert_refused_before_network placeholder-inrelease

set_lock_value DEBIAN_SNAPSHOT 2026-12-03
run_case invalid-snapshot 0 'DEBIAN_SNAPSHOT in inputs.lock' --keyring "$DROIDIAN_KEYRING"
assert_refused_before_network invalid-snapshot

cp -- "$TMP/original.lock" "$LOCK"
printf '%s\n' 'DROIDIAN_ARCHIVE_KEYRING_DEB=REPLACE-WITH-FILENAME.deb' 'DROIDIAN_ARCHIVE_KEYRING_SHA256=REPLACE-WITH-SHA256' > "$TMP/lock-overrides"
set_lock_values
run_case missing-keyring 1 'DROIDIAN_ARCHIVE_KEYRING_DEB pin in inputs.lock is not measured'
assert_refused_before_network missing-keyring

OPOS_DEBIAN_KEYRING="$TMP/missing-debian.gpg" \
    run_case missing-debian-keyring 1 'Debian archive keyring file missing' --keyring "$DROIDIAN_KEYRING"
assert_refused_before_network missing-debian-keyring

run_case missing-keyring-file 1 '--keyring file not found' --keyring "$TMP/missing-droidian.gpg"
assert_refused_before_network missing-keyring-file

set_lock_value DEBIAN_SUITE 'trixie # note'
run_case bad-suite 1 'DEBIAN_SUITE in inputs.lock must be a single Debian suite token' --keyring "$DROIDIAN_KEYRING"
assert_refused_before_network bad-suite
[ ! -e "$TMP/bad-suite" ] || die 'bad-suite: a refused run created the output directory'

mkdir -p -- "$TMP/refusal-keeps-outdir/rootfs" "$TMP/refusal-keeps-outdir/.build"
: > "$TMP/refusal-keeps-outdir/rootfs/keep"
: > "$TMP/refusal-keeps-outdir/.build/keep"
run_case refusal-keeps-outdir 1 'DEBIAN_SUITE in inputs.lock must be a single Debian suite token' --keyring "$DROIDIAN_KEYRING"
assert_refused_before_network refusal-keeps-outdir
[ -f "$TMP/refusal-keeps-outdir/rootfs/keep" ] && [ -f "$TMP/refusal-keeps-outdir/.build/keep" ] \
    || die 'refusal-keeps-outdir: a refused run removed existing output'

run_case dashdash-extra 1 'unexpected extra argument: extra' -- extra
assert_refused_before_network dashdash-extra

run_raw_case empty-operand-extra 1 'unexpected extra argument: B' "$TMP" '' B
assert_refused_before_network empty-operand-extra

run_raw_case dashdash-empty-operand 1 'unexpected extra argument: B' "$TMP" -- '' B
assert_refused_before_network dashdash-empty-operand

printf '%s\n' 'DROIDIAN_ARCHIVE_KEYRING_DEB=foo bar.deb' "DROIDIAN_ARCHIVE_KEYRING_SHA256=$zero_sha" > "$TMP/lock-overrides"
set_lock_values
run_case bad-keyring-name 1 'DROIDIAN_ARCHIVE_KEYRING_DEB in inputs.lock must be a valid .deb filename without a slash or whitespace'
assert_refused_before_network bad-keyring-name

printf '%s\n' 'DROIDIAN_ARCHIVE_KEYRING_DEB=--foo.deb' "DROIDIAN_ARCHIVE_KEYRING_SHA256=$zero_sha" > "$TMP/lock-overrides"
set_lock_values
run_case dash-keyring-name 1 'DROIDIAN_ARCHIVE_KEYRING_DEB in inputs.lock must be a valid .deb filename without a slash or whitespace'
assert_refused_before_network dash-keyring-name

for pin in DROIDIAN_ARCHIVE_KEYRING_MEMBER DROIDIAN_ARCHIVE_KEYRING_MEMBER_SHA256; do
    set_lock_value "$pin" REPLACE-WITH-ME
    run_case "placeholder-$pin" 1 "$pin pin in inputs.lock is not measured"
    assert_refused_before_network "placeholder-$pin"
    run_case "supplied-keyring-$pin" 1 'verify-rootfs.sh failed for' --keyring "$DROIDIAN_KEYRING"
    check_mmdebstrap_run "supplied-keyring-$pin"
done

for member in '' /usr/share/archive-keyrings/droidian.gpg ../droidian.gpg \
    usr/../droidian.gpg usr/share/droidian.asc 'usr/share/droidian key.gpg'; do
    set_lock_value DROIDIAN_ARCHIVE_KEYRING_MEMBER "$member"
    run_case invalid-member 1 'DROIDIAN_ARCHIVE_KEYRING_MEMBER in inputs.lock must be a relative .gpg path'
    assert_refused_before_network invalid-member
done

for hash in '' abc "$(printf '%064d' 0)0" "$(printf '%064d' 0 | tr 0 A)"; do
    set_lock_value DROIDIAN_ARCHIVE_KEYRING_MEMBER_SHA256 "$hash"
    run_case invalid-member-sha 1 'DROIDIAN_ARCHIVE_KEYRING_MEMBER_SHA256 in inputs.lock must be 64 lowercase hex characters'
    assert_refused_before_network invalid-member-sha
done

printf 'Droidian keyring package fixture\n' > "$KEYRING_FIXTURE"
keyring_sha=$(sha256sum "$KEYRING_FIXTURE" | awk '{print $1}')
keyring_name=droidian-archive-keyring_1_all.deb
printf '%s\n' "DROIDIAN_ARCHIVE_KEYRING_DEB=$keyring_name" "DROIDIAN_ARCHIVE_KEYRING_SHA256=$keyring_sha" > "$TMP/lock-overrides"
set_lock_values

printf 'Package: droidian-archive-keyring\nFilename: pool/%s\n\nPackage: unrelated\nSHA256: %s\n' \
    "$keyring_name" "$keyring_sha" > "$PACKAGES_FIXTURE"
run_case malformed-packages 1 "no Packages entry found for $keyring_name"
[ ! -e "$MMDEBSTRAP_CALLS" ] || die 'malformed-packages: mmdebstrap ran'

printf 'Package: droidian-archive-keyring\nFilename: pool/%s\nSHA256: %s\n' \
    "$keyring_name" "$keyring_sha" > "$PACKAGES_FIXTURE"
run_case keyring-pin 1 'verify-rootfs.sh failed for'
check_mmdebstrap_run keyring-pin

printf 'Package: droidian-archive-keyring\r\nFilename: pool/other-file_1_all.deb\r\nSHA256: %s\r\n\r\n' \
    "$zero_sha" > "$PACKAGES_FIXTURE"
printf 'Package: droidian-archive-keyring\r\nFilename: pool/%s\r\nSHA256: %s\r\n\r\n' \
    "$keyring_name" "$keyring_sha" >> "$PACKAGES_FIXTURE"
printf 'Package: droidian-archive-keyring\r\nFilename: pool/other-file_2_all.deb\r\nSHA256: %s\r\n' \
    "$(printf '%064d' 1)" >> "$PACKAGES_FIXTURE"
run_case crlf-packages 1 'verify-rootfs.sh failed for'
check_mmdebstrap_run crlf-packages

fixture_sha=$(printf 'Droidian index fixture\n' | sha256sum | awk '{print $1}')
changed_sha=$(printf 'Changed Droidian index fixture\n' | sha256sum | awk '{print $1}')

run_success() {
    local name="$1" cwd="$2"
    shift 2
    if ! (
        cd -- "$cwd" &&
            BUILD_PRODUCTS=1 bash "$BUILD/build-rootfs.sh" "$TMP/$name" "$@"
    ) > "$TMP/$name.log" 2>&1; then
        cat "$TMP/$name.log" >&2
        die "$name unexpectedly failed"
    fi
}

# Exercise all allowed version punctuation, edge whitespace, comments and EOF.
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
printf '  systemd  # plain\n\tphoc=1:0.31.0~rc1+gitA-2  # pinned' > "$BUILD/packages.txt"
run_success package-syntax "$TMP" --keyring "$DROIDIAN_KEYRING"
grep -Fxq -- '--include=systemd' "$MMDEBSTRAP_ARGS" || die 'trimmed plain package missing'
grep -Fxq -- '--include=phoc=1:0.31.0~rc1+gitA-2' "$MMDEBSTRAP_ARGS" || die 'valid version characters changed'
grep -Fxq 'package_pin=phoc=1:0.31.0~rc1+gitA-2' "$TMP/package-syntax/build-record.txt" \
    || die 'valid version pin not recorded'
printf 'systemd\nphoc\n' > "$BUILD/packages.txt"
run_success plain-packages "$TMP" --keyring "$DROIDIAN_KEYRING"
grep -Fxq -- '--include=phoc' "$MMDEBSTRAP_ARGS" || die 'plain phoc missing'
if grep -q '^package_pin=' "$TMP/plain-packages/build-record.txt"; then
    die 'plain packages unexpectedly recorded as pins'
fi
cp "$TMP/original.packages" "$BUILD/packages.txt"
printf 'PASS: pinned and plain-only package lists build with matching mock versions\n'

# Binary input refusals must happen before any download or mmdebstrap call.
binary="$TMP/kiosk fixture"
printf 'pinned kiosk fixture\n' > "$binary"
binary_sha=$(sha256sum < "$binary" | awk '{print $1}')
binary_bytes=$(wc -c < "$binary" | tr -d '[:space:]')
cp "$binary" "$TMP/binary-original"
ln -s "$binary" "$TMP/binary-link"
mkdir "$TMP/binary-directory"
binary_pins() {
    printf '%s\n' "DROIDIAN_INRELEASE_SHA256=$fixture_sha" \
        "OPOS_KIOSK_SHA256=$binary_sha" "OPOS_KIOSK_BYTES=$binary_bytes" \
        "OPOS_SETTINGS_SHA256=$binary_sha" "OPOS_SETTINGS_BYTES=$binary_bytes" > "$TMP/lock-overrides"
    set_lock_values
}
binary_pins
for defect in missing link directory; do
    run_case "kiosk-$defect" 0 'kiosk must be a regular file, not a symlink' \
        --keyring "$DROIDIAN_KEYRING" --kiosk "$TMP/binary-$defect"
    assert_refused_before_network "kiosk-$defect"
done
printf 'short\n' > "$TMP/wrong-size"
run_case kiosk-size 0 'kiosk byte size mismatch' --keyring "$DROIDIAN_KEYRING" --kiosk "$TMP/wrong-size"
assert_refused_before_network kiosk-size
printf 'PINNED kiosk fixture\n' > "$TMP/wrong-hash"
run_case kiosk-hash 0 'kiosk SHA-256 mismatch' --keyring "$DROIDIAN_KEYRING" --kiosk "$TMP/wrong-hash"
assert_refused_before_network kiosk-hash
for pin in OPOS_KIOSK_SHA256 OPOS_KIOSK_BYTES OPOS_KIOSK_SOURCE_COMMIT OPOS_KIOSK_ARTIFACT_RUN; do
    binary_pins
    printf '%s=REPLACE-WITH-ME\n' "$pin" >> "$TMP/lock-overrides"
    set_lock_values
    case "$pin" in
        OPOS_KIOSK_SHA256|OPOS_KIOSK_BYTES) message='kiosk pins must be measured' ;;
        *) message='kiosk source commit and artifact run pins must be measured' ;;
    esac
    run_case "placeholder-$pin" 0 "$message" --keyring "$DROIDIAN_KEYRING" --kiosk "$binary"
    assert_refused_before_network "placeholder-$pin"
done
for pin in OPOS_SETTINGS_SHA256 OPOS_SETTINGS_BYTES; do
    binary_pins
    printf '%s=UNSET\n' "$pin" >> "$TMP/lock-overrides"
    set_lock_values
    run_case "unset-$pin" 0 'settings pins must be measured' --keyring "$DROIDIAN_KEYRING" --settings "$binary"
    assert_refused_before_network "unset-$pin"
done
binary_pins
for defect in missing link directory; do
    run_case "settings-$defect" 0 'settings must be a regular file, not a symlink' \
        --keyring "$DROIDIAN_KEYRING" --settings "$TMP/binary-$defect"
    assert_refused_before_network "settings-$defect"
done
for defect in size hash; do
    case "$defect" in size) message='byte size' ;; hash) message='SHA-256' ;; esac
    run_case "settings-$defect" 0 "settings $message mismatch" \
        --keyring "$DROIDIAN_KEYRING" --settings "$TMP/wrong-$defect"
    assert_refused_before_network "settings-$defect"
done
printf 'PASS: invalid binary inputs and unmeasured pins are refused before network or mmdebstrap\n'

# chown is intentionally mocked in this suite. On an unprivileged host the real
# verifier must reject ownership, after the real customize hook installs bytes.
binary_pins
actual_uid=$(python3 -I -c 'import os; print(os.getuid())')
for kind in kiosk settings both; do
    args=(--keyring "$DROIDIAN_KEYRING")
    [ "$kind" = settings ] || args+=(--kiosk "$binary")
    [ "$kind" = kiosk ] || args+=(--settings "$binary")
    name="binary-$kind"
    : > "$CHOWN_LOG"
    if [ "$actual_uid" = 0 ]; then
        run_success "$name" "$TMP" "${args[@]}"
        record="$TMP/$name/build-record.txt"
    else
        BUILD_PRODUCTS=1 run_case "$name" 0 'owner must be root:root' "${args[@]}"
        record="$TMP/$name/.build/build-record.txt"
        if grep '^FAIL ' "$TMP/$name.log" | grep -v '^FAIL binaries '; then
            die "$name: unexpected verification failure"
        fi
    fi
    for label in kiosk settings; do
        case "$label" in
            kiosk) relative=usr/lib/opos/bin/opos-kiosk; absent=placeholder ;;
            settings) relative=usr/libexec/opos/opos-settings; absent=not-installed ;;
        esac
        path="$TMP/$name/rootfs/$relative"
        if [ "$kind" != both ] && [ "$kind" != "$label" ]; then
            grep -Fxq "$label=$absent" "$record" || die "$name: missing $label absence record"
            [ ! -e "$path" ] || die "$name: unexpected $label binary"
            continue
        fi
        expected="$label=installed sha256=$binary_sha bytes=$binary_bytes"
        if [ "$label" = kiosk ]; then
            expected="$expected source_commit=$(sed -n 's/^OPOS_KIOSK_SOURCE_COMMIT=//p' "$LOCK") artifact_run=$(sed -n 's/^OPOS_KIOSK_ARTIFACT_RUN=//p' "$LOCK")"
        fi
        grep -Fxq "$expected" "$record" || die "$name: wrong $label record"
        cmp "$binary" "$path" || die "$name: wrong installed bytes"
        python3 -I -c 'import os, stat, sys; m=os.lstat(sys.argv[1]).st_mode; sys.exit(not stat.S_ISREG(m) or stat.S_IMODE(m) != 0o755)' "$path"
        grep -Fxq -- "-h root:root $path" "$CHOWN_LOG" || die "$name: ownership not requested"
        if [ "$label" = settings ]; then
            python3 -I -c 'import os, stat, sys; m=os.lstat(sys.argv[1]).st_mode; sys.exit(not stat.S_ISDIR(m) or stat.S_IMODE(m) != 0o755)' "${path%/*}"
            grep -Fxq -- "-h root:root ${path%/*}" "$CHOWN_LOG" || die "$name: Settings directory ownership not requested"
        fi
    done
done

# A caller changing the input during repository retrieval cannot change the
# private copy installed by the hook.
if [ "$actual_uid" = 0 ]; then
    MUTATE_BINARY_AFTER_STAGING="$binary" run_success staged-kiosk "$TMP" --keyring "$DROIDIAN_KEYRING" --kiosk "$binary"
else
    BUILD_PRODUCTS=1 MUTATE_BINARY_AFTER_STAGING="$binary" \
        run_case staged-kiosk 0 'owner must be root:root' --keyring "$DROIDIAN_KEYRING" --kiosk "$binary"
fi
cmp "$TMP/binary-original" "$TMP/staged-kiosk/rootfs/usr/lib/opos/bin/opos-kiosk"
printf 'PASS: pinned binaries are staged, installed and recorded with exact bytes and metadata requests\n'

set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
run_success no-kiosk "$TMP" --keyring "$DROIDIAN_KEYRING"
grep -Fxq 'kiosk=placeholder' "$TMP/no-kiosk/build-record.txt"
grep -Fxq 'settings=not-installed' "$TMP/no-kiosk/build-record.txt"
grep -Fxq 'INFO kiosk=placeholder' "$TMP/no-kiosk.log"
[ ! -e "$TMP/no-kiosk/rootfs/usr/lib/opos/bin/opos-kiosk" ] || die 'no-kiosk: binary installed'
[ -x "$TMP/no-kiosk/rootfs/usr/lib/opos/bin/opos-placeholder" ] || die 'no-kiosk: missing placeholder'
[ ! -e "$TMP/no-kiosk/rootfs/usr/libexec/opos/opos-settings" ] || die 'no-kiosk: Settings installed with UNSET pins'
printf 'PASS: local build without binary arguments reports placeholder and Settings absence\n'

# Regression: pin-preserves-output
set_lock_value DROIDIAN_INRELEASE_SHA256 "$zero_sha"
mkdir -p "$TMP/pin-preserves-output/rootfs" "$TMP/pin-preserves-output/.build"
printf 'keep\n' > "$TMP/pin-preserves-output/rootfs/keep"
printf 'keep\n' > "$TMP/pin-preserves-output/.build/keep"
run_case pin-preserves-output 0 'Droidian InRelease sha256 mismatch' --keyring "$DROIDIAN_KEYRING"
[ -f "$TMP/pin-preserves-output/rootfs/keep" ] && [ -f "$TMP/pin-preserves-output/.build/keep" ] \
    || die 'pin-preserves-output: a rejected pin changed OUTDIR'
printf 'PASS: a rejected InRelease pin leaves both existing output trees intact\n'

# Regression: headroom
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
rm -f -- "$ID_CALLS"
BUILD_PRODUCTS=1 OPOS_ROOTFS_HEADROOM_MIB=not-a-number \
    run_case headroom 0 'OPOS_ROOTFS_HEADROOM_MIB must be a non-negative decimal integer' --keyring "$DROIDIAN_KEYRING"
assert_refused_before_network headroom
[ ! -e "$ID_CALLS" ] && [ ! -e "$TMP/headroom" ] || die 'headroom: called id or created OUTDIR'
printf 'PASS: invalid headroom is refused before any build tool runs or OUTDIR is created\n'

# Regression: apt-mismatch
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
BUILD_PRODUCTS=1 APT_LIST_MODE=mismatch \
    run_case apt-mismatch 0 'APT Droidian InRelease sha256 mismatch' --keyring "$DROIDIAN_KEYRING"
[ ! -e "$TMP/apt-mismatch/rootfs/packages-installed" ] || die 'apt-mismatch: packages were installed before refusal'
printf 'PASS: mismatched APT InRelease is refused before package installation\n'

BUILD_PRODUCTS=1 APT_LIST_AFTER_INSTALL=mismatch \
    run_case apt-changed-after-install 0 'APT Droidian InRelease sha256 mismatch' --keyring "$DROIDIAN_KEYRING"
[ -f "$TMP/apt-changed-after-install/rootfs/packages-installed" ] || die 'apt-changed-after-install: package marker missing'
printf 'PASS: customize rechecks the pin after package installation\n'

# Regression: apt-missing
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
BUILD_PRODUCTS=1 APT_LIST_MODE=missing \
    run_case apt-missing 1 'missing Droidian InRelease in APT lists' --keyring "$DROIDIAN_KEYRING"
printf 'PASS: missing APT InRelease is refused even with drift allowed\n'

# Regression: apt-ambiguous
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
BUILD_PRODUCTS=1 APT_LIST_MODE=ambiguous \
    run_case apt-ambiguous 1 'ambiguous Droidian InRelease in APT lists' --keyring "$DROIDIAN_KEYRING"
printf 'PASS: ambiguous APT InRelease is refused even with drift allowed\n'

# Regression: apt-drift
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
APT_LIST_MODE=mismatch OPOS_ALLOW_REPO_DRIFT=1 run_success apt-drift "$TMP" --keyring "$DROIDIAN_KEYRING"
[ -f "$TMP/apt-drift/rootfs/packages-installed" ] || die 'apt-drift: packages were not installed'
[ "$(grep -c 'WARNING: APT Droidian InRelease sha256 mismatch' "$TMP/apt-drift.log")" -eq 2 ] \
    || die 'apt-drift: expected warnings at extract and customize'
record="$TMP/apt-drift/build-record.txt"
grep -Fxq "droidian_inrelease_sha256_apt=$changed_sha" "$record" || die 'apt-drift: APT hash not recorded'
grep -Fxq 'droidian_inrelease_drift=yes' "$record" || die 'apt-drift: drift not recorded'
grep -Fxq "droidian_inrelease_sha256_actual=$fixture_sha" "$record" || die 'apt-drift: download fixture hash not recorded'
printf 'PASS: allowed APT drift records drift=yes and the hash APT used\n'

# Regression: rootfs-leaf-symlinks
export ROOTFS_SENTINELS="$TMP/rootfs-sentinels"
mkdir "$ROOTFS_SENTINELS"
printf 'sentinel\n' > "$TMP/rootfs-untouched"
for sentinel in motd image.json os-release; do
    cp "$TMP/rootfs-untouched" "$ROOTFS_SENTINELS/$sentinel"
done
cp -R "$ROOTFS_SENTINELS" "$TMP/rootfs-expected"
ROOTFS_LINK_CASE=leaves run_success rootfs-leaf-symlinks "$TMP" --keyring "$DROIDIAN_KEYRING"
root="$TMP/rootfs-leaf-symlinks/rootfs"
for leaf in etc/motd etc/opos/image.json usr/lib/os-release; do
    [ -f "$root/$leaf" ] && [ ! -L "$root/$leaf" ] || die "rootfs-leaf-symlinks: $leaf was not replaced"
done
[ "$(readlink "$root/etc/os-release")" = "../usr/lib/os-release" ] || die 'rootfs-leaf-symlinks: os-release link was not replaced'
diff -r "$TMP/rootfs-expected" "$ROOTFS_SENTINELS" || die 'rootfs-leaf-symlinks: files changed outside rootfs'
printf 'PASS: rootfs leaf symlinks are replaced and outside files are preserved\n'

# Regression: rootfs-parent-symlinks
for parent in etc/opos etc/systemd/system etc/systemd/system/opos.target.wants usr/lib usr/share/opos; do
    name="rootfs-parent-${parent//\//-}"
    BUILD_PRODUCTS=1 ROOTFS_LINK_CASE="$parent" \
        run_case "$name" 0 "symlink parent: $TMP/$name/rootfs/$parent" --keyring "$DROIDIAN_KEYRING"
    [ -L "$TMP/$name/rootfs/$parent" ] && [ ! -e "$TMP/$name/rootfs/etc/motd" ] &&
        [ ! -e "$TMP/$name/.build/apt-inrelease.sha256" ] || die "$name: customize wrote before refusing"
    diff -r "$TMP/rootfs-expected" "$ROOTFS_SENTINELS" || die "$name: files changed outside rootfs"
done
printf 'PASS: symlinked rootfs parents are refused before customization writes\n'

# Regression: failed rebuilds
outputs=(build-record.txt image-layout.txt packages.manifest opos-rootfs.img SHA256SUMS)
run_success rebuild "$TMP" --keyring "$DROIDIAN_KEYRING" --version first
mkdir "$TMP/previous"
for output in "${outputs[@]}"; do
    cp "$TMP/rebuild/$output" "$TMP/previous/$output"
done
run_case rebuild 0 'verify-rootfs.sh failed for' --keyring "$DROIDIAN_KEYRING" --version second
for output in "${outputs[@]}"; do
    cmp -s "$TMP/previous/$output" "$TMP/rebuild/$output" || die "failed verification changed $output"
done
BUILD_PRODUCTS=1 MKFS_FAIL=1 STUB_PACKAGE_VERSION=2 \
    run_case rebuild 0 'mkfs fixture failed' --keyring "$DROIDIAN_KEYRING" --version third
for output in "${outputs[@]}"; do
    cmp -s "$TMP/previous/$output" "$TMP/rebuild/$output" || die "failed mkfs changed $output"
done
(cd "$TMP/rebuild" && sha256sum -c SHA256SUMS)
printf 'PASS: failed verification and mkfs preserve every published output\n'

# Regression: output-symlinks
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
mkdir -p "$TMP/output-symlinks"
printf 'sentinel\n' > "$TMP/untouched"
for output in "${outputs[@]}"; do
    printf 'sentinel\n' > "$TMP/$output.sentinel"
    ln -s "$TMP/$output.sentinel" "$TMP/output-symlinks/$output"
done
run_success output-symlinks "$TMP" --keyring "$DROIDIAN_KEYRING"
links_ok=yes
for output in "${outputs[@]}"; do
    if [ -L "$TMP/output-symlinks/$output" ] || ! cmp -s "$TMP/$output.sentinel" "$TMP/untouched"; then
        printf 'FAIL: %s followed a symlink outside OUTDIR\n' "$output" >&2
        links_ok=no
    else
        printf 'PASS: %s replaced the symlink and preserved its sentinel\n' "$output"
    fi
done
[ "$links_ok" = yes ] || exit 1
record="$TMP/output-symlinks/build-record.txt"
grep -Fxq "droidian_inrelease_sha256_apt=$fixture_sha" "$record" || die 'APT hash not recorded for matching pin'
grep -Fxq 'droidian_inrelease_drift=no' "$record" || die 'matching pin recorded as drift'

mkdir -p "$TMP/output-directory/opos-rootfs.img"
run_case output-directory 0 'output name is a directory:' --keyring "$DROIDIAN_KEYRING"
[ -d "$TMP/output-directory/opos-rootfs.img" ] || die 'output-directory: directory was replaced'

# Regression: revision
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
git -c init.templateDir= init -q "$TMP/caller"
git -C "$TMP/caller" -c user.name=Fixture -c user.email=fixture@example.invalid \
    -c core.hooksPath=/dev/null -c commit.gpgSign=false commit -qm fixture --allow-empty
run_success revision "$TMP/caller" --keyring "$DROIDIAN_KEYRING"
record="$TMP/revision/build-record.txt"
if ! grep -Fxq 'revision=unknown' "$record" || ! grep -Fxq 'revision_dirty=unknown' "$record"; then
    grep '^revision' "$record" >&2
    die 'revision: a lane without Git metadata must report unknown'
fi
printf 'PASS: a lane without Git metadata ignores the caller repository\n'

# Regression: revision-dirty
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
checkout="$TMP/lane-checkout"
git -c init.templateDir= init -q "$checkout"
mkdir "$checkout/packaging"
cp -a "$TMP/opos-os" "$checkout/packaging/"
git -C "$checkout" add packaging
git -C "$checkout" -c user.name=Fixture -c user.email=fixture@example.invalid \
    -c core.hooksPath=/dev/null -c commit.gpgSign=false commit -qm fixture
revision=$(git -C "$checkout" rev-parse HEAD)
: > "$checkout/outside-lane"
BUILD="$checkout/packaging/opos-os/build" run_success revision-clean "$TMP" --keyring "$DROIDIAN_KEYRING"
record="$TMP/revision-clean/build-record.txt"
grep -Fxq "revision=$revision" "$record" || die 'revision-clean: lane HEAD was not recorded'
grep -Fxq 'revision_dirty=no' "$record" || die 'revision-clean: expected revision_dirty=no'
: > "$checkout/packaging/opos-os/untracked"
BUILD="$checkout/packaging/opos-os/build" run_success revision-dirty "$TMP" --keyring "$DROIDIAN_KEYRING"
grep -Fxq 'revision_dirty=yes' "$TMP/revision-dirty/build-record.txt" || die 'revision-dirty: expected revision_dirty=yes'
printf 'PASS: recorded lane HEAD and checked dirtiness only under packaging/opos-os\n'

# Regression: mounted-tree
set_lock_value DROIDIAN_INRELEASE_SHA256 "$fixture_sha"
mkdir -p "$TMP/mounted-tree/rootfs/shared mount" "$TMP/mounted-tree/.build"
printf 'keep\n' > "$TMP/mounted-tree/rootfs/shared mount/keep"
printf 'keep\n' > "$TMP/mounted-tree/.build/keep"
ln -s "$TMP/mounted-tree/rootfs" "$TMP/mount-alias"
BUILD_PRODUCTS=1 REPORTED_MOUNT="$TMP/mount-alias/shared mount" \
    run_case mounted-tree 0 'mount under build output:' --keyring "$DROIDIAN_KEYRING"
[ -f "$TMP/mounted-tree/rootfs/shared mount/keep" ] && [ -f "$TMP/mounted-tree/.build/keep" ] \
    || die 'mounted-tree: a mounted output or its sibling was removed'
printf 'PASS: a mount under the resolved rootfs path prevents removal of both trees\n'

# Regression: only the pinned member is accepted, even with other keyrings present.
printf '%s\n' "DROIDIAN_INRELEASE_SHA256=$fixture_sha" "DROIDIAN_ARCHIVE_KEYRING_DEB=$keyring_name" \
    "DROIDIAN_ARCHIVE_KEYRING_SHA256=$keyring_sha" > "$TMP/lock-overrides"
set_lock_values
for mode in missing symlink directory; do
    KEYRING_MODE="$mode" run_case "member-$mode" 0 'pinned keyring member must be a regular file, not a symlink'
    [ ! -e "$MMDEBSTRAP_CALLS" ] || die "member-$mode: mmdebstrap ran"
    [ ! -e "$TMP/member-$mode" ] || die "member-$mode: created OUTDIR"
done
KEYRING_MODE=mismatch run_case member-mismatch 0 'keyring member sha256 mismatch for usr/share/archive-keyrings/droidian.gpg'
[ ! -e "$MMDEBSTRAP_CALLS" ] || die 'member-mismatch: mmdebstrap ran'
[ ! -e "$TMP/member-mismatch" ] || die 'member-mismatch: created OUTDIR'
printf 'PASS: missing, symlinked, directory and hash-mismatched members are refused\n'

# Regression: pinned-keyring with the legacy keyring as a decoy.
run_success pinned-keyring "$TMP"
record="$TMP/pinned-keyring/build-record.txt"
grep -Fxq 'keyring_path=usr/share/archive-keyrings/droidian.gpg' "$record" \
    || die 'pinned-keyring: expected selected package path in the record'
grep -Fxq "keyring_sha256=$member_sha" "$record" || die 'pinned-keyring: selected the wrong bytes'
check_keyrings "$TMP/pinned-keyring/.build" "$OPOS_DEBIAN_KEYRING" "$DROIDIAN_KEYRING"
printf 'PASS: pinned keyring was chosen and recorded with a decoy present\n'

# Regression: workdir-mode
(
    umask 077
    run_success workdir-mode "$TMP" --keyring "$OPOS_DEBIAN_KEYRING"
)
check_keyrings "$TMP/workdir-mode/.build" "$OPOS_DEBIAN_KEYRING" "$OPOS_DEBIAN_KEYRING" asc
printf 'PASS: keyrings stay readable and use content-based extensions under umask 077\n'

# Regression: rootfs-mode
chmod 0700 "$TMP/opos-os/overlay"
run_success rootfs-mode "$TMP" --keyring "$DROIDIAN_KEYRING"
python3 -I -c 'import os, stat, sys; sys.exit(stat.S_IMODE(os.stat(sys.argv[1]).st_mode) != 0o755)' \
    "$TMP/rootfs-mode/rootfs" || die 'rootfs-mode: rootfs top directory is not 0755'
grep -Fxq -- "-h root:root $TMP/rootfs-mode/rootfs" "$CHOWN_LOG" || die 'rootfs-mode: root ownership was not set'
printf 'PASS: overlay directory mode 0700 still yields a root:root request and mode 0755 at the rootfs top\n'

# Regression: customize-created paths
overlay="$TMP/opos-os/overlay"
chmod 0666 "$overlay/etc/motd"
chmod 0777 "$overlay/usr/lib/opos/bin/opos-run"
# Exercise overlay-link ownership even when the shipped overlay has no links.
ln -s motd "$overlay/etc/motd.link"
for mask in 000 077; do
    name="customize-mode-$mask"
    existing=0
    if [ "$mask" = 000 ]; then
        existing=1
    fi
    : > "$CHOWN_LOG"
    (
        umask "$mask"
        ROOTFS_EXISTING_DIRS="$existing" run_success "$name" "$TMP" --keyring "$DROIDIAN_KEYRING"
    )
    python3 -I - "$TMP/$name/rootfs" "$overlay" "$CHOWN_LOG" "$existing" <<'PY'
from pathlib import Path
import stat
import sys

root, overlay, log = map(Path, sys.argv[1:4])
chowns = set(log.read_text().splitlines())
expected = {
    "etc/opos": (stat.S_IFDIR, 0o755, True),
    "etc/opos/image.json": (stat.S_IFREG, 0o644, True),
    "etc/systemd/system/opos.target.wants": (stat.S_IFDIR, 0o755, True),
}
existing = sys.argv[4] == "1"
for relative, mode in (("etc", 0o700), ("etc/systemd", 0o710), ("etc/systemd/system", 0o750)):
    expected[relative] = (stat.S_IFDIR, mode if existing else 0o755, not existing)

for source in sorted(overlay.rglob("*")):
    source_mode = source.lstat().st_mode
    relative = source.relative_to(overlay)
    if stat.S_ISREG(source_mode):
        expected[relative] = (stat.S_IFREG, 0o755 if source_mode & 0o111 else 0o644, True)
    elif stat.S_ISLNK(source_mode):
        expected[relative] = (stat.S_IFLNK, None, True)

for relative in (
    "etc/os-release",
    "etc/systemd/system/default.target",
    "etc/systemd/system/opos.target.wants/opos-kiosk.service",
    "etc/systemd/system/opos.target.wants/opos-linkd.service",
    "etc/systemd/system/opos.target.wants/opos-state.service",
):
    expected[relative] = (stat.S_IFLNK, None, True)

failed = False
for relative, (kind, mode, owned) in expected.items():
    path = root / relative
    actual = path.lstat().st_mode
    if stat.S_IFMT(actual) != kind:
        print(f"{path}: expected type {kind:#o}, found {stat.S_IFMT(actual):#o}", file=sys.stderr)
        failed = True
    if mode is not None and stat.S_IMODE(actual) != mode:
        print(f"{path}: expected mode {mode:04o}, found {stat.S_IMODE(actual):04o}", file=sys.stderr)
        failed = True
    if (f"-h root:root {path}" in chowns) != owned:
        print(f"{path}: expected root:root ownership request = {owned}", file=sys.stderr)
        failed = True
sys.exit(failed)
PY
    printf 'PASS: customize sets path types, modes and ownership under umask %s\n' "$mask"
done

printf 'PASS: build-rootfs\n'
