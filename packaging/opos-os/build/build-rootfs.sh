#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-rootfs.sh — build the OPOS rootfs (arm64) and the ext4 image that
# Halium loop-mounts as /userdata/rootfs.img on the Surface Duo (SM8150).
#
# Usage: build-rootfs.sh OUTDIR [--version V] [--keyring FILE] [--kiosk FILE] [--settings FILE]
#
# Runs as root on an arm64 Debian/Ubuntu host with mmdebstrap installed.
# This script writes a regular image file below OUTDIR with truncate and
# mkfs.ext4 -d, uses no loop or other block device, and never calls adb,
# fastboot or dd against a phone.

set -euo pipefail
IFS=$'\n\t'

# ---------------------------------------------------------------- constants --
readonly SCRIPT_NAME="build-rootfs.sh"
readonly REPO_URL="https://fortheloveof.studio/code/old-phone-os/"

# Droidian archive values live in inputs.lock.
readonly DROIDIAN_COMPONENTS="main"
# Update the InRelease pin deliberately in inputs.lock.
# A mismatch aborts the build unless OPOS_ALLOW_REPO_DRIFT=1.

# Image layout constants (see OUTDIR/image-layout.txt).
readonly ROOTFS_HEADROOM_MIB="${OPOS_ROOTFS_HEADROOM_MIB-2048}"
readonly ROOTFS_MIN_MIB=2048
readonly BOOT_IMG_MIB=96

# ------------------------------------------------------------------- helpers --
log() { printf '[%s] %s\n' "$SCRIPT_NAME" "$*" >&2; }
die() { printf '%s: error: %s\n' "$SCRIPT_NAME" "$*" >&2; exit 1; }

usage() {
    cat <<EOF
Usage: $SCRIPT_NAME OUTDIR [--version V] [--keyring FILE] [--kiosk FILE] [--settings FILE]

Build the OPOS rootfs into OUTDIR/rootfs and the ext4 image OUTDIR/opos-rootfs.img.

  --version V    OPOS version string (default: read from VERSION or "0.0.0-unstable")
  --keyring FILE OpenPGP keyring for the Droidian archive (binary or armored).
                 Without it the keyring .deb named in inputs.lock is downloaded
                 from the Droidian pool, sha256-verified against the Packages
                 index, and extracted.
  --kiosk FILE   Install the kiosk binary after checking its size and SHA-256 pins.
                 Without it the image uses the kiosk placeholder.
  --settings FILE Install Settings only with measured size and SHA-256 pins.
                 Without it no Settings binary is installed; UNSET pins refuse it.

Environment:
  OPOS_ALLOW_REPO_DRIFT=1   continue despite an InRelease sha256 mismatch
  OPOS_ROOTFS_HEADROOM_MIB  extra MiB over used space (default 2048)
  OPOS_DEBIAN_KEYRING       Debian archive keyring (default: /usr/share/keyrings/debian-archive-keyring.gpg)
  SOURCE_DATE_EPOCH         honoured if already set
EOF
}

need() {
    command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

# --------------------------------------------------------------- arguments --
need mkfs.ext4
need mmdebstrap
need sha256sum
need dpkg-query
need git
need curl
need tar
need dpkg-deb
need python3

OUTDIR=""
HAVE_OUTDIR=0
VERSION=""
KEYRING=""
KIOSK=""
SETTINGS=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --version)
            [ "$#" -ge 2 ] || die "--version requires an argument"
            VERSION="$2"; shift 2 ;;
        --version=*) VERSION="${1#*=}"; shift ;;
        --keyring)
            [ "$#" -ge 2 ] || die "--keyring requires an argument"
            KEYRING="$2"; shift 2 ;;
        --keyring=*) KEYRING="${1#*=}"; shift ;;
        --kiosk)
            [ "$#" -ge 2 ] && [ -n "$2" ] || die "--kiosk requires a file"
            KIOSK="$2"; shift 2 ;;
        --kiosk=*) KIOSK="${1#*=}"; [ -n "$KIOSK" ] || die "--kiosk requires a file"; shift ;;
        --settings)
            [ "$#" -ge 2 ] && [ -n "$2" ] || die "--settings requires a file"
            SETTINGS="$2"; shift 2 ;;
        --settings=*) SETTINGS="${1#*=}"; [ -n "$SETTINGS" ] || die "--settings requires a file"; shift ;;
        -h|--help) usage; exit 0 ;;
        --) shift; break ;;
        -*) die "unknown option: $1" ;;
        *)
            [ "$HAVE_OUTDIR" -eq 0 ] || die "unexpected extra argument: $1"
            OUTDIR="$1"; HAVE_OUTDIR=1; shift ;;
    esac
done

# Arguments after "--" are positional: the first is OUTDIR, any further one is refused.
while [ "$#" -gt 0 ]; do
    [ "$HAVE_OUTDIR" -eq 0 ] || die "unexpected extra argument: $1"
    OUTDIR="$1"; HAVE_OUTDIR=1; shift
done

[ -n "$OUTDIR" ] || { usage >&2; exit 2; }
case "$ROOTFS_HEADROOM_MIB" in
    ''|*[!0123456789]*) die "OPOS_ROOTFS_HEADROOM_MIB must be a non-negative decimal integer" ;;
esac
[ "$(id -u)" -eq 0 ] || die "must run as root (mmdebstrap --mode=root)"

SCRIPT_DIR="$(cd -- "$(dirname -- "$0")" && pwd)"
LANE_DIR="$(cd -- "$SCRIPT_DIR/.." && pwd -P)"
OVERLAY_DIR="$LANE_DIR/overlay"
INPUTS_LOCK="$SCRIPT_DIR/inputs.lock"
PACKAGES_TXT="$SCRIPT_DIR/packages.txt"
DENYLIST="$SCRIPT_DIR/denylist.txt"
HOOK="$SCRIPT_DIR/mmdebstrap-customize.sh"
PIN_HOOK="$SCRIPT_DIR/mmdebstrap-check-inrelease.sh"
VERIFY_SH="$SCRIPT_DIR/verify-rootfs.sh"

[ -f "$HOOK" ] && [ -x "$HOOK" ] || die "missing or non-executable hook: $HOOK"
[ -f "$PIN_HOOK" ] && [ -x "$PIN_HOOK" ] || die "missing or non-executable hook: $PIN_HOOK"
[ -d "$OVERLAY_DIR" ] || die "overlay not found: $OVERLAY_DIR"
[ -f "$INPUTS_LOCK" ] || die "inputs.lock not found: $INPUTS_LOCK"
[ -f "$PACKAGES_TXT" ] || die "packages.txt not found: $PACKAGES_TXT"
[ -x "$VERIFY_SH" ] || [ -f "$VERIFY_SH" ] || die "verify-rootfs.sh not found: $VERIFY_SH"

[ -r "$DENYLIST" ] || die "denylist.txt not readable: $DENYLIST"
INCLUDE_ARGS=()
PACKAGE_NAMES=' '
package_name_re='^[a-z0-9][a-z0-9+.-]*$'
package_version_re='^[A-Za-z0-9.+~:-]+$'
while IFS= read -r line || [ -n "$line" ]; do
    line="${line%%#*}"
    # Trim only the edges: whitespace inside a name or version is invalid.
    line="${line#"${line%%[![:space:]]*}"}"
    line="${line%"${line##*[![:space:]]}"}"
    [ -n "$line" ] || continue
    pkg="${line%%=*}"
    [[ $pkg =~ $package_name_re ]] || die "invalid package name: $pkg"
    if [[ "$line" == *=* ]]; then
        [[ ${line#*=} =~ $package_version_re ]] || die "invalid package version for $pkg: ${line#*=}"
    fi
    [[ "$PACKAGE_NAMES" != *" $pkg "* ]] || die "duplicate package name: $pkg"
    PACKAGE_NAMES+="$pkg "
    while IFS= read -r pat || [ -n "$pat" ]; do
        [[ "$pat" =~ ^[[:space:]]*(#|$) ]] && continue
        # shellcheck disable=SC2053 # Denylist entries are shell globs.
        if [[ "$pkg" == $pat ]]; then
            die "package $pkg matches denylist pattern $pat"
        fi
    done < "$DENYLIST"
    INCLUDE_ARGS+=(--include="$line")
done < "$PACKAGES_TXT"
[ "${#INCLUDE_ARGS[@]}" -gt 0 ] || die "packages.txt yielded no packages"

# ------------------------------------------------- inputs.lock value reader --
# inputs.lock lines look like:  NAME=VALUE  (or "NAME value"); comments with #.
lock_value() {
    local name="$1" line value=""
    line="$(grep -E "^[[:space:]]*${name}[[:space:]]*=" "$INPUTS_LOCK" | head -n1 || true)"
    if [ -n "$line" ]; then
        value="${line#*=}"
    else
        line="$(grep -E "^[[:space:]]*${name}[[:space:]]+" "$INPUTS_LOCK" | head -n1 || true)"
        [ -n "$line" ] && value="${line#*[[:space:]]}"
    fi
    if [ "${2:-}" != exact ]; then
        value="${value%%[[:space:]]*}"
    fi
    value="${value%\"}"; value="${value#\"}"
    printf '%s' "$value"
}

DEBIAN_SUITE="$(lock_value DEBIAN_SUITE exact)"
DEBIAN_SNAPSHOT="${OPOS_DEBIAN_SNAPSHOT-$(lock_value DEBIAN_SNAPSHOT exact)}"
DROIDIAN_SUITE="$(lock_value DROIDIAN_SUITE exact)"
DROIDIAN_REPO_URL="$(lock_value DROIDIAN_URL exact)"
DROIDIAN_INRELEASE_SHA256="$(lock_value DROIDIAN_INRELEASE_SHA256 exact)"
readonly DEBIAN_SUITE DEBIAN_SNAPSHOT DROIDIAN_SUITE DROIDIAN_REPO_URL DROIDIAN_INRELEASE_SHA256
readonly DEBIAN_MIRROR="http://snapshot.debian.org/archive/debian/${DEBIAN_SNAPSHOT}/"

[ -n "$DEBIAN_SUITE" ] || die "DEBIAN_SUITE is empty in inputs.lock"
suite_re='^[a-z0-9][a-z0-9._-]*$'
[[ $DEBIAN_SUITE =~ $suite_re ]] \
    || die "DEBIAN_SUITE in inputs.lock must be a single Debian suite token"
[[ "$DEBIAN_SNAPSHOT" =~ ^[0-9]{8}T[0-9]{6}Z$ ]] \
    || die "DEBIAN_SNAPSHOT in inputs.lock or OPOS_DEBIAN_SNAPSHOT must use YYYYMMDDTHHMMSSZ"
[ -n "$DROIDIAN_SUITE" ] || die "DROIDIAN_SUITE is empty in inputs.lock"
[[ $DROIDIAN_SUITE =~ $suite_re ]] \
    || die "DROIDIAN_SUITE in inputs.lock must be a single Droidian suite token"
if [[ ! "$DROIDIAN_REPO_URL" =~ ^https?:// || "$DROIDIAN_REPO_URL" == *[[:space:]]* || "$DROIDIAN_REPO_URL" == */ ]]; then
    die "DROIDIAN_URL in inputs.lock must begin with http:// or https:// and have no whitespace or trailing slash"
fi
if [[ "$DROIDIAN_INRELEASE_SHA256" == REPLACE-WITH* ]]; then
    die "DROIDIAN_INRELEASE_SHA256 pin in inputs.lock is not measured"
fi
sha256_re='^[0-9a-f]{64}$'
[[ $DROIDIAN_INRELEASE_SHA256 =~ $sha256_re ]] \
    || die "DROIDIAN_INRELEASE_SHA256 in inputs.lock must be 64 lowercase hex characters"

# Validate supplied binaries before downloads or changes to OUTDIR. Recheck the
# staged copies below so the installed bytes, rather than just the input path,
# are covered by the pins.
verify_binary() {
    local label="$1" file="$2" sha="$3" bytes="$4" actual
    [[ $sha =~ $sha256_re && $bytes =~ ^[1-9][0-9]*$ ]] \
        || die "$label pins must be measured SHA-256 and positive byte size (not UNSET or placeholders)"
    [ -f "$file" ] && [ ! -L "$file" ] \
        || die "$label must be a regular file, not a symlink: $file"
    actual="$(wc -c < "$file" | tr -d '[:space:]')"
    [ "$actual" = "$bytes" ] || die "$label byte size mismatch (expected $bytes, got $actual)"
    actual="$(sha256sum < "$file" | awk '{print $1}')"
    [ "$actual" = "$sha" ] || die "$label SHA-256 mismatch (expected $sha, got $actual)"
}
KIOSK_SHA="$(lock_value OPOS_KIOSK_SHA256 exact)"
KIOSK_BYTES="$(lock_value OPOS_KIOSK_BYTES exact)"
KIOSK_COMMIT="$(lock_value OPOS_KIOSK_SOURCE_COMMIT exact)"
KIOSK_RUN="$(lock_value OPOS_KIOSK_ARTIFACT_RUN exact)"
SETTINGS_SHA="$(lock_value OPOS_SETTINGS_SHA256 exact)"
SETTINGS_BYTES="$(lock_value OPOS_SETTINGS_BYTES exact)"
SETTINGS_PATH="$(lock_value OPOS_SETTINGS_INSTALL_PATH exact)"
KIOSK_RECORD=placeholder
SETTINGS_RECORD=not-installed
if [ -n "$KIOSK" ]; then
    verify_binary kiosk "$KIOSK" "$KIOSK_SHA" "$KIOSK_BYTES"
    [[ $KIOSK_COMMIT =~ ^[0-9a-f]{40}$ && $KIOSK_RUN =~ ^[1-9][0-9]*$ ]] \
        || die "kiosk source commit and artifact run pins must be measured"
    KIOSK_RECORD="installed sha256=$KIOSK_SHA bytes=$KIOSK_BYTES source_commit=$KIOSK_COMMIT artifact_run=$KIOSK_RUN"
fi
if [ -n "$SETTINGS" ]; then
    verify_binary settings "$SETTINGS" "$SETTINGS_SHA" "$SETTINGS_BYTES"
    [ "$SETTINGS_PATH" = /usr/libexec/opos/opos-settings ] \
        || die "OPOS_SETTINGS_INSTALL_PATH must be /usr/libexec/opos/opos-settings"
    SETTINGS_RECORD="installed sha256=$SETTINGS_SHA bytes=$SETTINGS_BYTES"
fi

if [ -n "$KEYRING" ]; then
    [ -f "$KEYRING" ] || die "--keyring file not found: $KEYRING"
    [ -r "$KEYRING" ] || die "--keyring file is not readable: $KEYRING"
else
    KEYRING_PKG_NAME="$(lock_value DROIDIAN_ARCHIVE_KEYRING_DEB exact)"
    KEYRING_PKG_SHA="$(lock_value DROIDIAN_ARCHIVE_KEYRING_SHA256 exact)"
    KEYRING_PKG_PATH="$(lock_value DROIDIAN_ARCHIVE_KEYRING_PATH)"
    KEYRING_MEMBER="$(lock_value DROIDIAN_ARCHIVE_KEYRING_MEMBER exact)"
    KEYRING_MEMBER_SHA="$(lock_value DROIDIAN_ARCHIVE_KEYRING_MEMBER_SHA256 exact)"
    if [[ "$KEYRING_PKG_NAME" == REPLACE-WITH* ]]; then
        die "DROIDIAN_ARCHIVE_KEYRING_DEB pin in inputs.lock is not measured; pass --keyring FILE instead"
    fi
    keyring_name_re='^[A-Za-z0-9][A-Za-z0-9._+~-]*\.deb$'
    [[ $KEYRING_PKG_NAME =~ $keyring_name_re ]] \
        || die "DROIDIAN_ARCHIVE_KEYRING_DEB in inputs.lock must be a valid .deb filename without a slash or whitespace"
    if [[ "$KEYRING_PKG_SHA" == REPLACE-WITH* ]]; then
        die "DROIDIAN_ARCHIVE_KEYRING_SHA256 pin in inputs.lock is not measured; pass --keyring FILE instead"
    fi
    [[ $KEYRING_PKG_SHA =~ $sha256_re ]] \
        || die "DROIDIAN_ARCHIVE_KEYRING_SHA256 in inputs.lock must be 64 lowercase hex characters"
    if [[ "$KEYRING_MEMBER" == REPLACE-WITH* ]]; then
        die "DROIDIAN_ARCHIVE_KEYRING_MEMBER pin in inputs.lock is not measured; pass --keyring FILE instead"
    fi
    keyring_member_re='^[A-Za-z0-9_+.-]+(/[A-Za-z0-9_+.-]+)*\.gpg$'
    [[ $KEYRING_MEMBER =~ $keyring_member_re && "$KEYRING_MEMBER" != *..* ]] \
        || die "DROIDIAN_ARCHIVE_KEYRING_MEMBER in inputs.lock must be a relative .gpg path without .. or whitespace"
    if [[ "$KEYRING_MEMBER_SHA" == REPLACE-WITH* ]]; then
        die "DROIDIAN_ARCHIVE_KEYRING_MEMBER_SHA256 pin in inputs.lock is not measured; pass --keyring FILE instead"
    fi
    [[ $KEYRING_MEMBER_SHA =~ $sha256_re ]] \
        || die "DROIDIAN_ARCHIVE_KEYRING_MEMBER_SHA256 in inputs.lock must be 64 lowercase hex characters"
    [ -n "$KEYRING_PKG_PATH" ] || KEYRING_PKG_PATH="pool/main/d/droidian-archive-keyring"
fi

DEBIAN_KEYRING="${OPOS_DEBIAN_KEYRING:-/usr/share/keyrings/debian-archive-keyring.gpg}"
[ -f "$DEBIAN_KEYRING" ] || die "Debian archive keyring file missing: $DEBIAN_KEYRING (install debian-archive-keyring or set OPOS_DEBIAN_KEYRING)"

# ------------------------------------------------------- identity / versions --
if [ -z "$VERSION" ]; then
    if [ -f "$LANE_DIR/VERSION" ]; then
        VERSION="$(tr -d '[:space:]' < "$LANE_DIR/VERSION")"
    fi
fi
[ -n "$VERSION" ] || VERSION="0.0.0-unstable"

lane_git() (
    unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE
    git --no-optional-locks -C "$LANE_DIR" "$@"
)
GIT_SHA=unknown
GIT_DIRTY=unknown
if [ "$(lane_git rev-parse --show-prefix 2>/dev/null)" = packaging/opos-os/ ] &&
    revision="$(lane_git rev-parse --verify HEAD 2>/dev/null)"; then
    GIT_SHA="$revision"
    if status="$(lane_git status --porcelain --untracked-files=all -- . 2>/dev/null)"; then
        GIT_DIRTY=no
        [ -z "$status" ] || GIT_DIRTY=yes
    fi
fi
GIT_SHA_SHORT="${GIT_SHA:0:12}"

if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
    if [ "$GIT_SHA" = unknown ] || ! SOURCE_DATE_EPOCH="$(lane_git log -1 --format=%ct "$GIT_SHA" 2>/dev/null)"; then
        die "SOURCE_DATE_EPOCH is unset and commit time is unavailable"
    fi
fi
case "$SOURCE_DATE_EPOCH" in
    ''|*[!0-9]*) die "SOURCE_DATE_EPOCH is not an integer: $SOURCE_DATE_EPOCH" ;;
esac
export SOURCE_DATE_EPOCH

BUILD_ID="opos-${VERSION}-${GIT_SHA_SHORT}-${SOURCE_DATE_EPOCH}"
log "BUILD_ID=$BUILD_ID"
export OPOS_OVERLAY_DIR="$OVERLAY_DIR"
export OPOS_BUILD_ID="$BUILD_ID" OPOS_VERSION="$VERSION" OPOS_REVISION="$GIT_SHA"
export OPOS_SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" OPOS_REPOSITORY_URL="$REPO_URL"

START_TIME="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

# ------------------------------------------------------ repository pinning --
# Stage the downloads until the archive and keyring pins have been checked.
STAGE_PARENT="$(cd -- "${TMPDIR:-/tmp}" && pwd -P)"
python3 -I -c '
import os
import sys

out, stage = map(os.path.realpath, sys.argv[1:])
if os.path.commonpath((out, stage)) == out:
    sys.exit("temporary download directory must be outside OUTDIR")
' "$OUTDIR" "$STAGE_PARENT"
STAGEDIR="$(mktemp -d "$STAGE_PARENT/opos-rootfs.XXXXXX")"
trap 'rm -rf -- "$STAGEDIR"' EXIT
INRELEASE="$STAGEDIR/InRelease"
PACKAGES_IDX="$STAGEDIR/Packages"
DRIFT="no"

mkdir -- "$STAGEDIR/binaries"
chmod 0700 "$STAGEDIR/binaries"
if [ -n "$KIOSK" ]; then
    cp -- "$KIOSK" "$STAGEDIR/binaries/opos-kiosk"
    verify_binary kiosk "$STAGEDIR/binaries/opos-kiosk" "$KIOSK_SHA" "$KIOSK_BYTES"
fi
if [ -n "$SETTINGS" ]; then
    cp -- "$SETTINGS" "$STAGEDIR/binaries/opos-settings"
    verify_binary settings "$STAGEDIR/binaries/opos-settings" "$SETTINGS_SHA" "$SETTINGS_BYTES"
fi

log "fetching Droidian InRelease"
curl -fsSL --retry 3 -o "$INRELEASE" "${DROIDIAN_REPO_URL}/dists/${DROIDIAN_SUITE}/InRelease" \
    || die "failed to fetch Droidian InRelease"

ACTUAL_INRELEASE_SHA="$(sha256sum "$INRELEASE" | awk '{print $1}')"
log "InRelease sha256: $ACTUAL_INRELEASE_SHA"

if [ "$ACTUAL_INRELEASE_SHA" != "$DROIDIAN_INRELEASE_SHA256" ]; then
    if [ "${OPOS_ALLOW_REPO_DRIFT:-0}" = "1" ]; then
        DRIFT="yes"
        log "WARNING: InRelease sha256 differs from the pinned value (DRIFT allowed by OPOS_ALLOW_REPO_DRIFT=1)"
    else
        die "Droidian InRelease sha256 mismatch.
  pinned:   $DROIDIAN_INRELEASE_SHA256
  actual:   $ACTUAL_INRELEASE_SHA
Refusing to build against an unpinned archive. Update DROIDIAN_INRELEASE_SHA256
deliberately, or re-run with OPOS_ALLOW_REPO_DRIFT=1 (records DRIFT in the build record)."
    fi
fi

log "fetching Droidian Packages index"
curl -fsSL --retry 3 -o "$PACKAGES_IDX" \
    "${DROIDIAN_REPO_URL}/dists/${DROIDIAN_SUITE}/${DROIDIAN_COMPONENTS}/binary-arm64/Packages" \
    || die "failed to fetch Droidian Packages index"

# ------------------------------------------------------------- keyring setup --
if [ -n "$KEYRING" ]; then
    KEYRING_SELECTED="$KEYRING"
    DROIDIAN_KEYRING="$KEYRING"
    log "using supplied keyring: $KEYRING"
else
    KEYRING_DEB="$STAGEDIR/$(basename "$KEYRING_PKG_NAME")"
    log "fetching $KEYRING_PKG_NAME"
    curl -fsSL --retry 3 -o "$KEYRING_DEB" \
        "${DROIDIAN_REPO_URL}/${KEYRING_PKG_PATH%/}/$(basename "$KEYRING_PKG_NAME")" \
        || die "failed to fetch $KEYRING_PKG_NAME"

    ACTUAL_DEB_SHA="$(sha256sum "$KEYRING_DEB" | awk '{print $1}')"
    [ "$ACTUAL_DEB_SHA" = "$KEYRING_PKG_SHA" ] \
        || die "keyring .deb sha256 mismatch (expected $KEYRING_PKG_SHA, got $ACTUAL_DEB_SHA)"

    # Cross-check against the SHA256: field of the matching Packages entry.
    IDX_SHA="$(awk -v pkg="$KEYRING_PKG_NAME" '
        function matches() {
            return p != "" && s != "" && (f == pkg ||
                (length(f) >= length(suffix) && substr(f, length(f) - length(suffix) + 1) == suffix))
        }
        BEGIN { suffix = "/" pkg }
        { sub(/\r$/, "") }
        NF == 0 {
            if (matches()) {
                print s
                found = 1
                exit
            }
            p = f = s = ""
            next
        }
        $1=="Package:" { p=$2 }
        $1=="Filename:" { f=$2 }
        $1=="SHA256:" { s=$2 }
        END { if (!found && matches()) print s }
    ' "$PACKAGES_IDX")"
    [ -n "$IDX_SHA" ] || die "no Packages entry found for $KEYRING_PKG_NAME"
    [ "$IDX_SHA" = "$KEYRING_PKG_SHA" ] \
        || die "inputs.lock sha256 disagrees with the Packages index for $KEYRING_PKG_NAME"

    log "extracting keyring from $KEYRING_PKG_NAME"
    KEYRING_TMP="$STAGEDIR/keyring-extract"
    mkdir -p "$KEYRING_TMP"
    dpkg-deb -x "$KEYRING_DEB" "$KEYRING_TMP"
    KEYRING_SELECTED="$KEYRING_MEMBER"
    DROIDIAN_KEYRING="$KEYRING_TMP/$KEYRING_SELECTED"
    [ -f "$DROIDIAN_KEYRING" ] && [ ! -L "$DROIDIAN_KEYRING" ] \
        || die "pinned keyring member must be a regular file, not a symlink: $KEYRING_MEMBER"
    ACTUAL_MEMBER_SHA="$(sha256sum "$DROIDIAN_KEYRING" | awk '{print $1}')"
    [ "$ACTUAL_MEMBER_SHA" = "$KEYRING_MEMBER_SHA" ] \
        || die "keyring member sha256 mismatch for $KEYRING_MEMBER (expected $KEYRING_MEMBER_SHA, got $ACTUAL_MEMBER_SHA)"
fi

KEYRING_DIR="$STAGEDIR/archive-keyrings"
mkdir -- "$KEYRING_DIR"
chmod 0755 "$KEYRING_DIR"
copy_keyring() {
    local source="$1" name="$2" extension=gpg
    if LC_ALL=C head -c 36 < "$source" | grep -q '^-----BEGIN PGP PUBLIC KEY BLOCK-----$'; then
        extension=asc
    fi
    cp -L -- "$source" "$KEYRING_DIR/$name.$extension" || return
    chmod 0644 "$KEYRING_DIR/$name.$extension" || return
    printf '%s\n' "$name.$extension"
}
copy_keyring "$DEBIAN_KEYRING" debian-archive-keyring >/dev/null
DROIDIAN_KEYRING_NAME="$(copy_keyring "$DROIDIAN_KEYRING" droidian-archive-keyring)"

# ---------------------------------------------------------- output setup ----
mkdir -p -- "$OUTDIR"
OUTDIR="$(cd -- "$OUTDIR" && pwd -P)"
ROOTFS="$OUTDIR/rootfs"
WORKDIR="$OUTDIR/.build"
OUTPUT_NAMES=(build-record.txt image-layout.txt packages.manifest opos-rootfs.img SHA256SUMS)
for output in "${OUTPUT_NAMES[@]}"; do
    [ ! -d "$OUTDIR/$output" ] || die "output name is a directory: $OUTDIR/$output"
done
BUILD_LOCK="$OUTDIR/.build-lock"
mkdir -- "$BUILD_LOCK" || die "cannot acquire build lock: $BUILD_LOCK"
trap 'if [ -n "$STAGEDIR" ]; then rm -rf -- "$STAGEDIR"; fi; rmdir -- "$BUILD_LOCK"' EXIT

check_mounts() {
    if [ "$(uname -s)" = Linux ]; then
        cat /proc/self/mountinfo
    else
        mount
    fi | python3 -I -c '
import os
import re
import sys

trees = tuple(map(os.path.realpath, sys.argv[1:]))
mounts = sys.stdin.readlines()
if not mounts:
    sys.exit("mount table is empty")
for line in mounts:
    if sys.platform == "linux":
        path = re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), line.split(" ")[4])
    else:
        match = re.fullmatch(r".*? on (/.*) \(.*\)\n", line)
        if not match:
            sys.exit(f"could not parse mount entry: {line.rstrip()}")
        path = match[1]
    path = os.path.realpath(path)
    if any(path == tree or path.startswith(tree.rstrip("/") + "/") for tree in trees):
        sys.exit(f"mount under build output: {path}")
' "$ROOTFS" "$WORKDIR"
}
check_mounts || die "cannot safely reset $ROOTFS or $WORKDIR"
rm -rf -- "$ROOTFS" "$WORKDIR"
mkdir -p "$ROOTFS"
mv -- "$STAGEDIR" "$WORKDIR"
STAGEDIR=""
# APT's unprivileged user needs to traverse this directory to read the keys.
chmod 0755 "$WORKDIR"
KEYRING_DIR="$WORKDIR/archive-keyrings"
KEYRING_PATH="$KEYRING_DIR/$DROIDIAN_KEYRING_NAME"
export OPOS_BINARY_STAGE="$WORKDIR/binaries"

# APT names the list by URI, with the scheme removed and slashes replaced.
inrelease_name() {
    local uri="${1#*://}"
    uri="${uri%/}"
    uri="${uri//_/%5f}"
    printf '%s_dists_%s_InRelease' "${uri//\//_}" "$2"
}
OPOS_DROIDIAN_INRELEASE_NAME="$(inrelease_name "$DROIDIAN_REPO_URL" "$DROIDIAN_SUITE")"
OPOS_DEBIAN_INRELEASE_NAME="$(inrelease_name "$DEBIAN_MIRROR" "$DEBIAN_SUITE")"
export OPOS_DROIDIAN_INRELEASE_NAME OPOS_DEBIAN_INRELEASE_NAME
export OPOS_DROIDIAN_INRELEASE_SHA256="$DROIDIAN_INRELEASE_SHA256"
export OPOS_APT_INRELEASE_SHA_FILE="$WORKDIR/apt-inrelease.sha256"

# ------------------------------------------------------------- mmdebstrap ----
log "running mmdebstrap into $ROOTFS"
mmdebstrap \
    --arch=arm64 \
    --variant=minbase \
    --mode=root \
    --aptopt='APT::Install-Recommends "false"' \
    --keyring="$KEYRING_DIR" \
    --components="$DROIDIAN_COMPONENTS" \
    --include=ca-certificates,apt \
    "${INCLUDE_ARGS[@]}" \
    --extract-hook="$PIN_HOOK" \
    --customize-hook="$HOOK" \
    "$DEBIAN_SUITE" \
    "$ROOTFS" \
    "deb $DEBIAN_MIRROR $DEBIAN_SUITE $DROIDIAN_COMPONENTS" \
    "deb $DROIDIAN_REPO_URL $DROIDIAN_SUITE $DROIDIAN_COMPONENTS"

APT_INRELEASE_SHA=""
if ! read -r APT_INRELEASE_SHA < "$OPOS_APT_INRELEASE_SHA_FILE" ||
    [[ ! "$APT_INRELEASE_SHA" =~ $sha256_re ]]; then
    die "Droidian InRelease hash from APT is missing or invalid"
fi
[ "$APT_INRELEASE_SHA" = "$DROIDIAN_INRELEASE_SHA256" ] || DRIFT=yes

# ------------------------------------------------------------- build record --
END_TIME="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
MMDEBSTRAP_VERSION="$(mmdebstrap --version 2>/dev/null | head -n1 || echo unknown)"
HOST_NAME="$(hostname 2>/dev/null || uname -n)"
KEYRING_SHA="$(sha256sum "$KEYRING_PATH" | awk '{print $1}')"

{
    echo "# OPOS build record"
    echo "build_id=$BUILD_ID"
    echo "version=$VERSION"
    echo "revision=$GIT_SHA"
    echo "revision_dirty=$GIT_DIRTY"
    echo "source_date_epoch=$SOURCE_DATE_EPOCH"
    echo "repository_url=$REPO_URL"
    echo "host=$HOST_NAME"
    echo "mmdebstrap_version=$MMDEBSTRAP_VERSION"
    echo "start_time_utc=$START_TIME"
    echo "end_time_utc=$END_TIME"
    echo "debian_snapshot=$DEBIAN_SNAPSHOT"
    echo "debian_mirror=$DEBIAN_MIRROR"
    echo "droidian_suite=$DROIDIAN_SUITE"
    echo "droidian_repo_url=$DROIDIAN_REPO_URL"
    echo "droidian_inrelease_sha256_pinned=$DROIDIAN_INRELEASE_SHA256"
    echo "droidian_inrelease_sha256_actual=$ACTUAL_INRELEASE_SHA"
    echo "droidian_inrelease_sha256_apt=$APT_INRELEASE_SHA"
    echo "droidian_inrelease_drift=$DRIFT"
    echo "keyring_source=$([ -n "$KEYRING" ] && echo "supplied:$KEYRING" || echo "downloaded:$KEYRING_PKG_NAME")"
    echo "keyring_path=$KEYRING_SELECTED"
    echo "keyring_sha256=$KEYRING_SHA"
    echo "kiosk=$KIOSK_RECORD"
    echo "settings=$SETTINGS_RECORD"
    for include in "${INCLUDE_ARGS[@]}"; do
        entry="${include#--include=}"
        if [[ "$entry" == *=* ]]; then
            printf 'package_pin=%s\n' "$entry"
        fi
    done
    # Echo every inputs.lock value verbatim.
    echo "# inputs.lock"
    grep -vE '^[[:space:]]*(#|$)' "$INPUTS_LOCK" || true
} > "$WORKDIR/build-record.txt"

# ------------------------------------------------------------- image layout --
cat > "$WORKDIR/image-layout.txt" <<EOF
# OPOS image layout (Surface Duo gen 1, SM8150, Halium)
# SPDX-License-Identifier: GPL-3.0-or-later

rootfs.img -> /userdata/rootfs.img
    Halium loop-mounts this file as the container rootfs.
    Kernel cmdline: datapart=/dev/sda6
    ext4, label "opos-root", built with mkfs.ext4 -d (no block device written).

state -> volatile tmpfs (256 MiB) at /var/lib/opos-state, mounted by opos-state-mount.
    Nothing is written to userdata for state. NOT part of this build.
    Saved history and on-device model placement wait for the owner's decisions (ADR section 7).

boot.img -> boot_a / boot_b
    ${BOOT_IMG_MIB} MiB each. First boot is a RAM boot; never written by this build.

build_id: $BUILD_ID
EOF

# --------------------------------------------------------------- verification --
log "verifying rootfs"
if ! bash "$VERIFY_SH" "$ROOTFS" "$WORKDIR/build-record.txt"; then
    die "verify-rootfs.sh failed for $ROOTFS — build aborted"
fi

# ------------------------------------------------------------------ manifest --
log "writing packages.manifest"
# shellcheck disable=SC2016 # dpkg-query expands its format fields.
chroot "$ROOTFS" dpkg-query -W -f '${Package}\t${Version}\t${Architecture}\n' \
    | LC_ALL=C sort > "$WORKDIR/packages.manifest"

# --------------------------------------------------------------- rootfs.img --
log "building $OUTDIR/opos-rootfs.img"

# Deterministic UUID from BUILD_ID (32 hex digits in the 8-4-4-4-12 layout, all lowercase).
UUID="$(printf '%s' "$BUILD_ID" | sha256sum | awk '{print $1}')"
UUID="${UUID:0:8}-${UUID:8:4}-${UUID:12:4}-${UUID:16:4}-${UUID:20:12}"

USED_KIB="$(du -sx --block-size=1024 "$ROOTFS" | awk '{print $1}')"
SIZE_MIB="$(python3 -I -c '
import sys
used, headroom, minimum = map(int, sys.argv[1:])
print(max(used // 1024 + headroom, minimum))
' "$USED_KIB" "$ROOTFS_HEADROOM_MIB" "$ROOTFS_MIN_MIB")"
log "used ${USED_KIB} KiB -> image ${SIZE_MIB} MiB (headroom ${ROOTFS_HEADROOM_MIB} MiB, min ${ROOTFS_MIN_MIB} MiB)"

IMG="$WORKDIR/opos-rootfs.img"
truncate -s "${SIZE_MIB}MiB" "$IMG"

E2FSPROGS_FAKE_TIME="$SOURCE_DATE_EPOCH" mkfs.ext4 \
    -d "$ROOTFS" \
    -L opos-root \
    -U "$UUID" \
    -E hash_seed="$UUID" \
    -T default \
    "$IMG"

# --------------------------------------------------------------- sha256sums --
log "writing SHA256SUMS"
( cd "$WORKDIR" && sha256sum opos-rootfs.img packages.manifest > SHA256SUMS )

# Keep the previous files available for rollback while installing the new set.
python3 -I - "$WORKDIR" "$OUTDIR" "${OUTPUT_NAMES[@]}" <<'PY'
import os
from pathlib import Path
import sys

work, out = map(Path, sys.argv[1:3])
names = sys.argv[3:]
previous = work / "previous"
previous.mkdir()
for name in names:
    destination = out / name
    if destination.is_dir():
        sys.exit(f"output name is a directory: {destination}")
    if destination.is_symlink():
        (previous / name).symlink_to(os.readlink(destination))
    elif destination.exists():
        os.link(destination, previous / name)

installed = []
try:
    for name in names:
        os.replace(work / name, out / name)
        installed.append(name)
except OSError:
    for name in reversed(installed):
        backup = previous / name
        if backup.is_symlink() or backup.exists():
            os.replace(backup, out / name)
        else:
            (out / name).unlink()
    raise

for backup in previous.iterdir():
    backup.unlink()
previous.rmdir()
PY

log "done: $OUTDIR/opos-rootfs.img ($SIZE_MIB MiB, uuid $UUID)"
exit 0
