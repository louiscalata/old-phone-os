#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later

set -uo pipefail

ROOTFS="${1:-}"
if [[ -z "$ROOTFS" ]]; then
  echo "FAIL usage: $0 ROOTFS_DIR [BUILD_RECORD]" >&2
  exit 1
fi

if ! ROOTFS=$(cd -- "$ROOTFS" && pwd -P); then
  printf 'FAIL cannot access rootfs %s\n' "$1" >&2
  exit 1
fi
DENYLIST="$(dirname "$0")/denylist.txt"
FAIL=0

pass() { echo "PASS $1"; }
fail() { echo "FAIL $1 ${detail:+$detail}"; FAIL=1; }

detail="rootfs top directory mode must be 0755: $ROOTFS"
if python3 -I -c 'import os, stat, sys; sys.exit(stat.S_IMODE(os.stat(sys.argv[1]).st_mode) != 0o755)' "$ROOTFS"; then
  pass root-mode
else
  fail root-mode
fi

check_path_mode() {
  local check="$1" relative="$2" kind="$3" mode="$4"
  detail="$relative must be a $kind with mode $mode"
  if python3 -I - "$ROOTFS/$relative" "$kind" "$mode" <<'PY'
import os
import stat
import sys

path, kind, expected = sys.argv[1:]
try:
    mode = os.lstat(path).st_mode
except OSError:
    sys.exit(1)
is_expected_type = stat.S_ISDIR if kind == "directory" else stat.S_ISREG
sys.exit(not is_expected_type(mode) or stat.S_IMODE(mode) != int(expected, 8))
PY
  then
    pass "$check"
  else
    fail "$check"
  fi
}

check_path_mode opos-dir-mode etc/opos directory 0755
check_path_mode image-json-mode etc/opos/image.json 'regular file' 0644
check_path_mode opos-wants-mode etc/systemd/system/opos.target.wants directory 0755

# a
status_file="$ROOTFS/var/lib/dpkg/status"
deny_ok=1
detail="$status_file or $DENYLIST missing or unreadable"
if [[ -r "$status_file" && -r "$DENYLIST" ]]; then
  if pkgs=$(awk '
    function check_package() {
      if (package_field) {
        if (status_fields != 1 || !valid_status) invalid = 1
        else if (present) print pkg
      }
      package_field = status_fields = valid_status = present = 0
    }
    { sub(/\r$/, "") }
    /^[[:space:]]*$/ { check_package(); next }
    tolower($0) ~ /^package:/ {
      package_field = 1
      pkg = $0
      sub(/^[^:]+:[[:blank:]]*/, "", pkg)
      sub(/[[:blank:]]+$/, "", pkg)
    }
    tolower($0) ~ /^status:/ {
      status_fields++
      status = $0
      sub(/^[^:]+:[[:blank:]]*/, "", status)
      sub(/[[:blank:]]+$/, "", status)
      words = split(status, parts, /[[:blank:]]+/)
      present = parts[3] ~ /^(installed|unpacked|half-installed|half-configured|triggers-awaited|triggers-pending)$/
      valid_status = words == 3 &&
        parts[1] ~ /^(unknown|install|hold|deinstall|purge)$/ &&
        parts[2] ~ /^(ok|reinstreq)$/ &&
        (present || parts[3] ~ /^(not-installed|config-files)$/)
    }
    END { check_package(); exit invalid }
  ' "$status_file"); then
    while IFS= read -r pkg; do
      [[ -n "$pkg" ]] || continue
      while IFS= read -r pat || [[ -n "$pat" ]]; do
        [[ "$pat" =~ ^[[:space:]]*(#|$) ]] && continue
        # shellcheck disable=SC2053 # Denylist entries are shell globs.
        if [[ "$pkg" == $pat ]]; then
          detail="present package $pkg matches denylist pattern $pat"
          deny_ok=0
          break 2
        fi
      done < "$DENYLIST"
    done <<< "$pkgs"
  else
    detail="cannot parse $status_file"
    deny_ok=0
  fi
else
  deny_ok=0
fi
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $deny_ok -eq 1 ]] && pass a || fail a

# Exact package pins are checked against the rootfs database, never the host's.
packages_txt="$(dirname "$0")/packages.txt"
detail="$packages_txt or $status_file missing or unreadable"
if [[ -r "$packages_txt" && -r "$status_file" ]]; then
  while IFS= read -r entry || [[ -n "$entry" ]]; do
    entry="${entry%%#*}"
    entry="${entry#"${entry%%[![:space:]]*}"}"
    entry="${entry%"${entry##*[![:space:]]}"}"
    [[ "$entry" == *=* ]] || continue
    pkg="${entry%%=*}"
    expected="${entry#*=}"
    if actual=$(awk -v wanted="$pkg" '
      function check_package() {
        if (pkg == wanted) {
          if (status !~ /^[^[:blank:]]+[[:blank:]]+ok[[:blank:]]+installed$/)
            print "<not installed: " status ">"
          else if (version_fields != 1 || version == "")
            print "<missing or ambiguous Version>"
          else print version
        }
        pkg = status = version = ""
        version_fields = 0
      }
      { sub(/\r$/, "") }
      /^[[:space:]]*$/ { check_package(); next }
      {
        field = tolower($1)
        value = $0
        sub(/^[^:]+:[[:blank:]]*/, "", value)
        sub(/[[:blank:]]+$/, "", value)
        if (field == "package:") pkg = value
        if (field == "status:") status = value
        if (field == "version:") { version = value; version_fields++ }
      }
      END { check_package() }
    ' "$status_file"); then
      actual="${actual:-<not installed>}"
      detail="package $pkg expected version $expected, actual version $actual"
      if [[ "$actual" == "$expected" ]]; then
        pass "package-pin $pkg=$expected"
      else
        fail package-pin
      fi
    else
      detail="cannot read version for $pkg (expected $expected) from $status_file"
      fail package-pin
    fi
  done < "$packages_txt"
else
  fail package-pin
fi

# b
b_ok=1
detail=""
for dir in usr/bin usr/libexec; do
  found=$(find "$ROOTFS/$dir" -maxdepth 1 \( -type f -o -type l \) -name phosh -print -quit 2>/dev/null)
  if [[ -n "$found" ]]; then detail="denied executable $found"; b_ok=0; fi
done
found=$(find "$ROOTFS/usr/lib" -type d -name phosh -exec find {} -maxdepth 1 \( -type f -o -type l \) -name phosh -print -quit \; 2>/dev/null)
if [[ -n "$found" ]]; then detail="denied executable $found"; b_ok=0; fi
found=$(find "$ROOTFS/usr" \( -type f -o -type l \) -name waydroid -print -quit 2>/dev/null)
if [[ -n "$found" ]]; then detail="denied executable $found"; b_ok=0; fi
shopt -s nocasematch
while IFS= read -r -d '' f; do
  base=${f##*/}
  if [[ "$base" == *launcher*desktop || "$base" == *phosh*desktop || "$base" == *waydroid*desktop ]]; then
    detail="denied desktop entry $f"
    b_ok=0
    break
  fi
done < <(find "$ROOTFS/usr/share/applications" -type f -name '*.desktop' -print0 2>/dev/null)
shopt -u nocasematch
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $b_ok -eq 1 ]] && pass b || fail b

# c
c_ok=1
osrel="$ROOTFS/usr/lib/os-release"
imgjson="$ROOTFS/etc/opos/image.json"
etc_osrel="$ROOTFS/etc/os-release"
detail=""
if [[ ! -f "$osrel" ]] || ! grep -qEx 'ID=(opos|"opos")' "$osrel"; then
  detail="missing or invalid ID in $osrel"
  c_ok=0
fi
if [[ ! -L "$etc_osrel" || "$(readlink "$etc_osrel")" != "../usr/lib/os-release" ]]; then
  detail="missing or incorrect os-release link $etc_osrel"
  c_ok=0
fi
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $c_ok -eq 1 ]] && pass c || fail c

# d
detail="missing or invalid hostname in $ROOTFS/etc/hostname"
d_ok=1
if [[ -f "$ROOTFS/etc/hostname" ]]; then
  host=$(cat "$ROOTFS/etc/hostname")
  host=${host//$'\n'/}
  [[ "$host" == "opos" ]] || d_ok=0
else
  d_ok=0
fi
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $d_ok -eq 1 ]] && pass d || fail d

# e
e_ok=1
def_target="$ROOTFS/etc/systemd/system/default.target"
detail="missing or incorrect default target $def_target"
if [[ -L "$def_target" ]]; then
  t=$(readlink "$def_target")
  [[ "$t" == "../../../usr/lib/systemd/system/opos.target" ]] || e_ok=0
else
  e_ok=0
fi
for svc in opos-kiosk opos-linkd; do
  want="$ROOTFS/etc/systemd/system/opos.target.wants/$svc.service"
  if [[ ! -e "$want" ]]; then
    detail="missing wanted unit $want"
    e_ok=0
  fi
done
if found=$(grep -rlE 'OnFailure=.*(phosh|getty)' "$ROOTFS/etc/systemd/system" "$ROOTFS/usr/lib/systemd/system" 2>/dev/null); then
  detail="denied OnFailure in $found"
  e_ok=0
fi
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $e_ok -eq 1 ]] && pass e || fail e

# Reject stale service identities in unit names, dependencies and account entries.
detail="stale opos-link identity or unreadable service configuration"
if python3 -I - "$ROOTFS" <<'PY'
import os
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
old_identity = re.compile(r"(?<![\w-])opos-link\b(?!-v)")
directories = [
    f"{prefix}/{suffix}"
    for prefix in ("usr/lib", "lib", "usr/local/lib", "etc", "run")
    for suffix in ("systemd/system", "systemd/system-preset", "sysusers.d", "tmpfiles.d")
] + [f"run/systemd/generator{suffix}" for suffix in ("", ".early", ".late")]

def scan_error(error):
    raise error

failed = False
try:
    for directory in directories:
        base = root / directory
        if not base.exists() and not base.is_symlink():
            continue
        for parent, dirs, files in os.walk(base, onerror=scan_error):
            for name in dirs + files:
                path = Path(parent) / name
                values = [name]
                if path.is_symlink():
                    values.append(os.readlink(path))
                elif path.is_file():
                    values.extend(line for line in path.read_text().splitlines()
                                  if not line.lstrip().startswith(("#", ";")))
                if any(old_identity.search(value) for value in values):
                    print(f"FAIL link-identity stale opos-link identity in {path}")
                    failed = True
except (OSError, UnicodeError) as error:
    print(f"FAIL link-identity {error}")
    failed = True
sys.exit(failed)
PY
then
  pass link-identity
else
  fail link-identity
fi

# f
f_ok=1
detail=""
for dir in usr/lib/systemd/system lib/systemd/system usr/local/lib/systemd/system \
    etc/systemd/system run/systemd/system run/systemd/generator.early \
    run/systemd/generator run/systemd/generator.late; do
  units="$ROOTFS/$dir"
  if ! python3 -I -c '
import os
from pathlib import Path
import re
import subprocess
import sys

root = Path(sys.argv[1]).absolute()
denied = re.compile(r"modemmanager|ofono|phosh", re.IGNORECASE)
units = Path(sys.argv[2])
unit_suffix = re.compile(r"[.](automount|device|mount|path|scope|service|slice|socket|swap|target|timer)$")

def denied_target(link):
    # Resolve absolute links relative to the image and follow chains,
    # including links in intermediate directory components.
    parts = list(link.relative_to(root).parts)
    resolved = []
    followed = set()
    following_unit_link = False
    while parts:
        part = parts.pop(0)
        if part in ("", "."):
            continue
        if part == "..":
            if resolved:
                resolved.pop()
            continue
        if following_unit_link and not parts and denied.search(part):
            return part
        candidate = root.joinpath(*resolved, part)
        if candidate.is_symlink():
            state = (candidate, tuple(parts))
            if state in followed or len(followed) >= 40:
                return None
            followed.add(state)
            if not parts:
                following_unit_link = True
            target = os.readlink(candidate)
            if target.startswith("/"):
                resolved = []
            parts[:0] = target.split("/")
        else:
            resolved.append(part)
    return None

try:
    units.stat()
except FileNotFoundError:
    if units.is_symlink():
        raise
    sys.exit(0)

entries = subprocess.check_output([
    "find", f"{units}/", "(", "-type", "f", "-o", "-type", "l", ")", "-print0",
])
failed = False
for entry in entries.split(b"\0"):
    if not entry:
        continue
    link = Path(os.fsdecode(entry)).absolute()
    is_link = link.is_symlink()
    if denied.search(link.name):
        # Only a top-level unit link can mask a unit by its own name.
        if link.parent == units and unit_suffix.search(link.name) and is_link and os.readlink(link) == "/dev/null":
            continue
        print(f"FAIL f denied unit file {link}")
        failed = True
    if not is_link:
        continue
    target = denied_target(link)
    if target:
        print(f"FAIL f link {link} resolves to denied unit {target}")
        failed = True
sys.exit(failed)
' "$ROOTFS" "$units"; then
    detail="unit scan failed in $units"
    f_ok=0
  fi
done
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $f_ok -eq 1 ]] && pass f || fail f

# g
g_ok=1
for bin in opos-run opos-session opos-placeholder; do
  if [[ ! -x "$ROOTFS/usr/lib/opos/bin/$bin" ]]; then
    detail="missing executable $ROOTFS/usr/lib/opos/bin/$bin"
    g_ok=0
  fi
done
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $g_ok -eq 1 ]] && pass g || fail g
for prog in opos-kiosk opos-linkd; do
  p="$ROOTFS/usr/lib/opos/bin/$prog"
  if [[ -x "$p" ]]; then
    if grep -a -q "PLACEHOLDER" "$p" 2>/dev/null; then
      echo "INFO $prog PLACEHOLDER"
    else
      echo "INFO $prog real"
    fi
  else
    echo "INFO $prog missing"
  fi
done

# The builder passes its unpublished record explicitly; standalone verification
# uses the published sibling record. Legacy overlay-only fixtures have no record.
record="${2:-$ROOTFS/../build-record.txt}"
if [[ $# -ge 2 || -e "$record" || -L "$record" ]]; then
  detail="installed binaries must match the build record"
  if python3 -I - "$ROOTFS" "$record" <<'PY'
from hashlib import sha256
from pathlib import Path
import re
import stat
import sys

root, record = map(Path, sys.argv[1:])
try:
    if not stat.S_ISREG(record.lstat().st_mode):
        raise ValueError("build record must be a regular file")
    lines = record.read_text(encoding="utf-8").splitlines()
    for label, relative, absent in (
        ("kiosk", "usr/lib/opos/bin/opos-kiosk", "placeholder"),
        ("settings", "usr/libexec/opos/opos-settings", "not-installed"),
    ):
        entries = [line[len(label) + 1:] for line in lines if line.startswith(label + "=")]
        if len(entries) != 1:
            raise ValueError(f"expected one {label} entry in build record")
        value = entries[0]
        path = root / relative
        if value == absent:
            if path.exists() or path.is_symlink():
                raise ValueError(f"{label}={absent} but binary exists: {relative}")
            print(f"INFO {label}={absent}")
            continue
        pattern = r"installed sha256=([0-9a-f]{64}) bytes=([1-9][0-9]*)"
        if label == "kiosk":
            pattern += r" source_commit=[0-9a-f]{40} artifact_run=[1-9][0-9]*"
        match = re.fullmatch(pattern, value)
        if not match:
            raise ValueError(f"invalid {label} entry in build record")
        for parent in Path(relative).parents:
            if (root / parent).is_symlink():
                raise ValueError(f"{label} has symlink parent: {parent}")
        metadata = path.lstat()
        if not stat.S_ISREG(metadata.st_mode):
            raise ValueError(f"{label} must be a regular file, not a symlink")
        if stat.S_IMODE(metadata.st_mode) != 0o755:
            raise ValueError(f"{label} mode must be 0755")
        if metadata.st_size != int(match[2]):
            raise ValueError(f"{label} byte size mismatch")
        if sha256(path.read_bytes()).hexdigest() != match[1]:
            raise ValueError(f"{label} SHA-256 mismatch")
        if metadata.st_uid != 0 or metadata.st_gid != 0:
            raise ValueError(f"{label} owner must be root:root")
        if label == "settings":
            directory = path.parent.lstat()
            if (not stat.S_ISDIR(directory.st_mode) or
                    stat.S_IMODE(directory.st_mode) != 0o755 or
                    directory.st_uid != 0 or directory.st_gid != 0):
                raise ValueError("settings directory must be 0755 root:root")
        print(f"INFO {label}={value}")
except (OSError, ValueError) as error:
    print(f"FAIL binaries {error}")
    sys.exit(1)
PY
  then
    pass binaries
  else
    fail binaries
  fi
else
  echo "INFO binaries build record unavailable (overlay-only verification)"
fi

# h
h_ok=1
check_manifest() {
python3 -I - "$imgjson" "$osrel" <<'PYJSON'
import json
from pathlib import Path
import re
import sys

manifest, os_release = map(Path, sys.argv[1:])

def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate key {key}")
        result[key] = value
    return result

try:
    data = json.loads(manifest.read_text(encoding="utf-8"), object_pairs_hook=unique_keys)
    strings = {"build_id", "version", "revision", "repository_url"}
    if type(data) is not dict or data.keys() != strings | {"format", "source_date_epoch"}:
        raise ValueError("expected exactly six manifest keys")
    if type(data["format"]) is not int or data["format"] != 2:
        raise ValueError("format must be integer 2")
    if type(data["source_date_epoch"]) is not int:
        raise ValueError("source_date_epoch must be an integer")
    for key in sorted(strings):
        if type(data[key]) is not str or not data[key].strip():
            raise ValueError(f"{key} must be a non-empty string")
    entries = [line[len("BUILD_ID="):] for line in os_release.read_text(encoding="utf-8").split("\n")
               if line.startswith("BUILD_ID=")]
    if len(entries) != 1:
        raise ValueError(f"expected one BUILD_ID in {os_release}")
    build_id = entries[0]
    if len(build_id) >= 2 and build_id[0] == build_id[-1] == chr(34):
        build_id = re.sub(r"\\([\\\"$`])", r"\1", build_id[1:-1])
    elif len(build_id) >= 2 and build_id[0] == build_id[-1] == chr(39):
        build_id = build_id[1:-1]
    if data["build_id"] != build_id:
        raise ValueError(f"build_id differs from BUILD_ID in {os_release}")
except (OSError, ValueError) as error:
    print(f"{manifest}: {error}")
    sys.exit(1)
PYJSON
}
if ! detail=$(check_manifest); then
  h_ok=0
fi
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $h_ok -eq 1 ]] && pass h || fail h

# i
i_ok=1
state_unit="$ROOTFS/usr/lib/systemd/system/opos-state.service"
state_want="$ROOTFS/etc/systemd/system/opos.target.wants/opos-state.service"
state_bin="$ROOTFS/usr/lib/opos/bin/opos-state-mount"
if [[ ! -f "$state_unit" || ! -e "$state_want" || ! -x "$state_bin" ]]; then
  detail="missing state unit, wanted link or executable: $state_unit $state_want $state_bin"
  i_ok=0
fi
# shellcheck disable=SC2015 # A failed PASS write also fails the check.
[[ $i_ok -eq 1 ]] && pass i || fail i

exit $FAIL
