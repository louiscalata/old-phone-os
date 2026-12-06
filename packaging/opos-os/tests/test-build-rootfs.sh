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
export REAL_SHA256SUM

cat > "$STUBS/id" <<'STUB'
#!/usr/bin/env bash
[ "$#" -eq 1 ] && [ "$1" = -u ] || exit 1
printf '0\n'
STUB

for cmd in mkfs.ext4 dpkg-query; do
    printf '#!/usr/bin/env bash\nexit 0\n' > "$STUBS/$cmd"
done

cat > "$STUBS/dpkg-deb" <<'STUB'
#!/usr/bin/env bash
set -eu
[ "$#" -eq 3 ] && [ "$1" = -x ] || exit 1
printf '\001\002' > "$3/fixture.gpg"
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
printf 'called\n' >> "$MMDEBSTRAP_CALLS"
if [ "$1" = --version ]; then
    printf 'mmdebstrap test stub\n'
else
    printf '%s\n' "$@" > "$MMDEBSTRAP_ARGS"
    for arg in "$@"; do
        case "$arg" in
            --keyring=*)
                path="${arg#--keyring=}"
                if [ -L "$path" ]; then
                    kind=symlink
                elif [ -f "$path" ]; then
                    kind=regular
                else
                    kind=missing
                fi
                checksum=unavailable
                if [ -f "$path" ]; then
                    checksum="$(cksum < "$path")"
                fi
                printf '%s %s\n' "$kind" "$checksum" >> "$MMDEBSTRAP_KEYRINGS"
                ;;
        esac
    done
fi
STUB

chmod +x "$STUBS"/*
export PATH="$STUBS:$PATH" SOURCE_DATE_EPOCH=1
export OPOS_DEBIAN_KEYRING="$TMP/debian.gpg"
export CURL_LOG="$TMP/curl.log" MMDEBSTRAP_CALLS="$TMP/mmdebstrap.calls"
export CURL_CALLS="$TMP/curl.calls"
export MMDEBSTRAP_ARGS="$TMP/mmdebstrap.args" MMDEBSTRAP_KEYRINGS="$TMP/mmdebstrap.keyrings"
export KEYRING_FIXTURE="$TMP/keyring.deb" PACKAGES_FIXTURE="$TMP/Packages"
: > "$PACKAGES_FIXTURE"
unset OPOS_DEBIAN_SNAPSHOT
DROIDIAN_KEYRING="$TMP/droidian.gpg"
printf '\001\002' > "$DROIDIAN_KEYRING"
printf '\001\002' > "$OPOS_DEBIAN_KEYRING"

run_case() {
    local name="$1" drift="$2" message="$3" status=0
    shift 3
    rm -f -- "$MMDEBSTRAP_CALLS" "$MMDEBSTRAP_ARGS" "$MMDEBSTRAP_KEYRINGS" "$CURL_LOG" "$CURL_CALLS"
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
    rm -f -- "$MMDEBSTRAP_CALLS" "$MMDEBSTRAP_ARGS" "$MMDEBSTRAP_KEYRINGS" "$CURL_LOG" "$CURL_CALLS"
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

check_mmdebstrap_run() {
    local name="$1" snapshot debian_suite droidian_url droidian_suite

    grep -Fq -- 'DRIFT allowed by OPOS_ALLOW_REPO_DRIFT=1' "$TMP/$name.log" || die "$name: drift was not reported"
    [ -f "$MMDEBSTRAP_CALLS" ] || die "$name: mmdebstrap did not run"
    printf '%s\n' "--keyring=$OPOS_DEBIAN_KEYRING" \
        "--keyring=$TMP/$name/.build/droidian-archive-keyring.gpg" > "$TMP/expected-keyrings"
    grep '^--keyring=' "$MMDEBSTRAP_ARGS" > "$TMP/actual-keyrings" || die "$name: keyrings missing"
    diff -u "$TMP/expected-keyrings" "$TMP/actual-keyrings" || die "$name: incorrect keyrings or order"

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
printf 'regular %s\n' "$(cksum < "$OPOS_DEBIAN_KEYRING")" "$(cksum < "$DROIDIAN_KEYRING")" \
    > "$TMP/expected-keyring-checksums"
cmp -s "$TMP/expected-keyring-checksums" "$MMDEBSTRAP_KEYRINGS" \
    || die 'keyring-symlink: expected regular keyrings with matching checksums'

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

printf 'PASS: build-rootfs (19 cases)\n'
