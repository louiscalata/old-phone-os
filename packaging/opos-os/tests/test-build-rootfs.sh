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
printf '\001\002' > "$3/fixture.gpg"
case "${KEYRING_MODE:-single}" in
    ambiguous) printf '\003\004' > "$3/other.gpg" ;;
    canonical)
        mkdir -p "$3/usr/share/keyrings"
        printf '\003\004' > "$3/usr/share/keyrings/droidian-archive-keyring.gpg"
        ;;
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
        printf 'Package: systemd\nStatus: install ok installed\n' > "$root/var/lib/dpkg/status"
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

cp -- "$TMP/original.lock" "$LOCK"
run_case drift 1 'verify-rootfs.sh failed for' --keyring "$DROIDIAN_KEYRING"
check_mmdebstrap_run drift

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

# Regression: ambiguous-keyring
printf '%s\n' "DROIDIAN_INRELEASE_SHA256=$fixture_sha" "DROIDIAN_ARCHIVE_KEYRING_DEB=$keyring_name" \
    "DROIDIAN_ARCHIVE_KEYRING_SHA256=$keyring_sha" > "$TMP/lock-overrides"
set_lock_values
BUILD_PRODUCTS=1 KEYRING_MODE=ambiguous run_case ambiguous-keyring 0 'ambiguous Droidian archive keyring'
[ ! -e "$MMDEBSTRAP_CALLS" ] || die 'ambiguous-keyring: mmdebstrap ran'
grep -Fq 'fixture.gpg' "$TMP/ambiguous-keyring.log"
grep -Fq 'other.gpg' "$TMP/ambiguous-keyring.log"
printf 'PASS: two noncanonical keyrings are listed and refused\n'

# Regression: canonical-keyring
printf '%s\n' "DROIDIAN_INRELEASE_SHA256=$fixture_sha" "DROIDIAN_ARCHIVE_KEYRING_DEB=$keyring_name" \
    "DROIDIAN_ARCHIVE_KEYRING_SHA256=$keyring_sha" > "$TMP/lock-overrides"
set_lock_values
KEYRING_MODE=canonical run_success canonical-keyring "$TMP"
record="$TMP/canonical-keyring/build-record.txt"
canonical_sha=$(printf '\003\004' | sha256sum | awk '{print $1}')
grep -Fxq 'keyring_path=usr/share/keyrings/droidian-archive-keyring.gpg' "$record" \
    || die 'canonical-keyring: expected selected package path in the record'
grep -Fxq "keyring_sha256=$canonical_sha" "$record" || die 'canonical-keyring: selected the wrong bytes'
printf 'PASS: canonical keyring was chosen and recorded when several were present\n'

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

# Call the customize hook directly so its refusal can be checked against the
# exact rootfs state it received, without the surrounding build's writes.
prepare_customize() {
    local fixture="$1" root="$1/rootfs"
    mkdir -p "$root/etc" "$root/var/lib/apt/lists"
    chmod 0700 "$root"
    printf 'Droidian index fixture\n' > "$root/var/lib/apt/lists/droidian_InRelease"
    printf 'keep\n' > "$root/etc/keep"
    ln -s keep "$root/etc/motd"
    cp -a "$TMP/opos-os/overlay" "$fixture/overlay"
}

run_customize() {
    local fixture="$1" build_id="$2"
    OPOS_OVERLAY_DIR="$fixture/overlay" OPOS_BUILD_ID="$build_id" \
        OPOS_VERSION=0.1-test OPOS_REVISION=deadbeef OPOS_SOURCE_DATE_EPOCH=1 \
        OPOS_REPOSITORY_URL=https://example.invalid/opos \
        OPOS_DROIDIAN_INRELEASE_NAME=droidian_InRelease OPOS_DEBIAN_INRELEASE_NAME=debian_InRelease \
        OPOS_DROIDIAN_INRELEASE_SHA256="$fixture_sha" OPOS_APT_INRELEASE_SHA_FILE="$fixture/apt.sha256" \
        bash "$BUILD/mmdebstrap-customize.sh" "$fixture/rootfs"
}

snapshot_rootfs() {
    python3 -I - "$1" <<'PY'
from hashlib import sha256
import os
from pathlib import Path
import stat
import sys

root = Path(sys.argv[1])
for path in [root, *sorted(root.rglob("*"))]:
    entry = path.lstat()
    payload = None
    if stat.S_ISLNK(entry.st_mode):
        payload = os.readlink(path)
    elif stat.S_ISREG(entry.st_mode):
        payload = sha256(path.read_bytes()).hexdigest()
    print(repr((str(path.relative_to(root)), entry.st_mode, entry.st_uid,
                entry.st_gid, entry.st_ino, entry.st_mtime_ns, entry.st_ctime_ns, payload)))
PY
}

expect_customize_refusal() {
    local fixture="$1" message="$2" build_id="${3:-test-build}" status=0
    : > "$CHOWN_LOG"
    snapshot_rootfs "$fixture/rootfs" > "$fixture/before"
    run_customize "$fixture" "$build_id" > "$fixture/log" 2>&1 || status=$?
    if [ "$status" -ne 1 ] || ! grep -Fxq -- "mmdebstrap-customize: $message" "$fixture/log"; then
        cat "$fixture/log" >&2
        die "${fixture##*/} returned $status (expected exit 1 and message: $message)"
    fi
    snapshot_rootfs "$fixture/rootfs" > "$fixture/after"
    diff -u "$fixture/before" "$fixture/after" && [ ! -s "$CHOWN_LOG" ] &&
        [ ! -e "$fixture/apt.sha256" ] && [ ! -L "$fixture/apt.sha256" ] ||
        die "${fixture##*/}: customize wrote before refusing"
    printf 'PASS: %s refused before customization writes\n' "${fixture##*/}"
}

fixture="$TMP/customize-file-parent"
prepare_customize "$fixture"
printf 'keep parent\n' > "$fixture/rootfs/etc/opos"
expect_customize_refusal "$fixture" "parent is not a directory: $fixture/rootfs/etc/opos"

fixture="$TMP/customize-wrong-destination-type"
prepare_customize "$fixture"
mkdir -p "$fixture/rootfs/etc/opos/image.json"
expect_customize_refusal "$fixture" "destination has the wrong type: $fixture/rootfs/etc/opos/image.json"

fixture="$TMP/customize-overlay-fifo"
prepare_customize "$fixture"
mkfifo "$fixture/overlay/etc/unsupported.fifo"
expect_customize_refusal "$fixture" 'unsupported overlay entry: etc/unsupported.fifo'

required_unit=usr/lib/systemd/system/opos-state.service
fixture="$TMP/customize-missing-input"
prepare_customize "$fixture"
rm "$fixture/overlay/$required_unit"
expect_customize_refusal "$fixture" "overlay input missing or not a regular file: $required_unit"

fixture="$TMP/customize-linked-input"
prepare_customize "$fixture"
mv "$fixture/overlay/$required_unit" "$fixture/overlay/$required_unit.real"
ln -s opos-state.service.real "$fixture/overlay/$required_unit"
expect_customize_refusal "$fixture" "overlay input missing or not a regular file: $required_unit"

fixture="$TMP/customize-multiline-build-id"
prepare_customize "$fixture"
expect_customize_refusal "$fixture" 'OPOS_BUILD_ID must fit on one os-release line' $'line one\nline two'

fixture="$TMP/customize-missing-build-id-placeholder"
prepare_customize "$fixture"
sed '/^BUILD_ID=@BUILD_ID@$/d' "$TMP/opos-os/overlay/usr/lib/os-release" > "$fixture/overlay/usr/lib/os-release"
expect_customize_refusal "$fixture" "missing BUILD_ID placeholder in $fixture/overlay/usr/lib/os-release"

fixture="$TMP/customize-quoted-build-id"
prepare_customize "$fixture"
build_id="leading \"quote\" \\backslash \$dollar \`backquote\` trailing"
if ! run_customize "$fixture" "$build_id" > "$fixture/log" 2>&1; then
    cat "$fixture/log" >&2
    die 'customize-quoted-build-id unexpectedly failed'
fi
python3 -I - "$fixture/rootfs/usr/lib/os-release" "$build_id" <<'PY'
from pathlib import Path
import re
import sys

release, expected = sys.argv[1:]
values = [line[len("BUILD_ID="):] for line in Path(release).read_text(encoding="utf-8").split("\n")
          if line.startswith("BUILD_ID=")]
if len(values) != 1 or not re.fullmatch(r'"(?:[^"\\$`]|\\["\\$`])*"', values[0]):
    sys.exit(f"expected one safely double-quoted BUILD_ID line, got {values!r}")
if re.sub(r'\\(["\\$`])', r'\1', values[0][1:-1]) != expected:
    sys.exit(f"BUILD_ID did not round-trip: {values[0]!r}")
PY
printf 'PASS: customize writes one quoted BUILD_ID that round-trips\n'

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
    "etc/systemd/system/opos.target.wants/opos-link.service",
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
