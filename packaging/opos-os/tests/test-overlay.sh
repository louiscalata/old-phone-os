#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Host-side test for the OPOS OS image overlay (packaging/opos-os/overlay).
# Runs WITHOUT root. Checks:
#   1. every overlay file written by the I1 lanes exists and is non-empty
#   2. /usr/lib/os-release parses (KEY=VALUE per non-comment line) and carries
#      ID=opos and BUILD_ID=@BUILD_ID@
#   3. no forbidden string anywhere under overlay/ (phosh, phoc -S, OnFailure,
#      "Debian GNU/Linux"), with one documented exception: the preset line
#      "disable phosh.service"
#   4. the four shipped shell scripts pass `sh -n`
#   5. opos-run honours $OPOS_BIN_DIR: placeholder path when the real binary is
#      missing, real exec when a stub is present
#   6. state mount behavior and service dependencies
#   7. format rules of the shipped configuration
#
# Usage: sh packaging/opos-os/tests/test-overlay.sh [path-to-overlay-root]
# Exit status: 0 if every check passed, 1 otherwise.

set -u

OVERLAY="${1:-}"
if [ -z "$OVERLAY" ]; then
    OVERLAY="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)/overlay"
fi

if [ ! -d "$OVERLAY" ]; then
    printf 'FAIL: overlay directory not found: %s\n' "$OVERLAY"
    exit 1
fi

PASS_COUNT=0
FAIL_COUNT=0

pass() {
    PASS_COUNT=$((PASS_COUNT + 1))
    printf 'PASS: %s\n' "$1"
}

fail() {
    FAIL_COUNT=$((FAIL_COUNT + 1))
    printf 'FAIL: %s\n' "$1"
}

# ---------------------------------------------------------------------------
# 1. required files
# ---------------------------------------------------------------------------

REQUIRED_FILES="
usr/lib/os-release
etc/hostname
etc/hosts
etc/issue
etc/issue.net
etc/motd
usr/share/opos/branding/wordmark.txt
usr/share/opos/branding/README
usr/lib/sysusers.d/opos.conf
usr/lib/tmpfiles.d/opos.conf
usr/lib/systemd/system/opos.target
usr/lib/systemd/system/opos-linkd.service
usr/lib/systemd/system/opos-kiosk.service
usr/lib/systemd/system/opos-state.service
usr/lib/systemd/system-preset/00-opos.preset
usr/lib/opos/bin/opos-run
usr/lib/opos/bin/opos-placeholder
usr/lib/opos/bin/opos-session
usr/lib/opos/bin/opos-state-mount
"

for rel in $REQUIRED_FILES; do
    path="$OVERLAY/$rel"
    if [ ! -f "$path" ]; then
        fail "missing overlay file: $rel"
    elif [ ! -s "$path" ]; then
        fail "empty overlay file: $rel"
    else
        pass "present: $rel"
    fi
done

# ---------------------------------------------------------------------------
# 2. os-release parses and carries the required keys
# ---------------------------------------------------------------------------

OS_RELEASE="$OVERLAY/usr/lib/os-release"

if [ -f "$OS_RELEASE" ]; then
    bad_lines=""
    lineno=0
    while IFS= read -r line || [ -n "$line" ]; do
        lineno=$((lineno + 1))
        case "$line" in
            ''|\#*) continue ;;
        esac
        case "$line" in
            *=*)
                case "${line%%=*}" in
                    ''|*[!A-Za-z0-9_]*) bad_lines="$bad_lines $lineno" ;;
                esac
                ;;
            *) bad_lines="$bad_lines $lineno" ;;
        esac
    done < "$OS_RELEASE"

    if [ -n "$bad_lines" ]; then
        fail "os-release: non KEY=VALUE lines at:$bad_lines"
    else
        pass "os-release: every non-comment line is KEY=VALUE"
    fi

    if grep -q '^ID=opos$' "$OS_RELEASE"; then
        pass "os-release: ID=opos"
    else
        fail "os-release: ID=opos not found"
    fi

    if grep -q '^BUILD_ID=@BUILD_ID@$' "$OS_RELEASE"; then
        pass "os-release: BUILD_ID=@BUILD_ID@ (unsubstituted placeholder)"
    elif grep -q '^BUILD_ID=' "$OS_RELEASE"; then
        fail "os-release: BUILD_ID is set but not the @BUILD_ID@ placeholder"
    else
        fail "os-release: BUILD_ID= missing"
    fi
else
    fail "os-release: cannot parse, file missing"
fi

# ---------------------------------------------------------------------------
# 3. forbidden strings
# ---------------------------------------------------------------------------

scan() {
    grep -rn "$@" "$scan_root" || [ "$?" -eq 1 ]
}

check_forbidden_strings() {
    scan_root="$1"
    # The only allowed occurrence of "phosh" is the preset's disable line.
    if phosh_hits=$(scan -i 'phosh'); then
        forbidden_hits=""
        while IFS= read -r hit; do
            case "$hit" in
                ''|*/usr/lib/systemd/system-preset/00-opos.preset:*:disable\ phosh.service) continue ;;
            esac
            forbidden_hits="$forbidden_hits
    $hit"
        done <<EOF_HITS
$phosh_hits
EOF_HITS
        if [ -n "$forbidden_hits" ]; then
            fail "forbidden string 'phosh' found:$forbidden_hits"
        else
            pass "no forbidden 'phosh' references (preset disable line allowed)"
        fi
    else
        fail "phosh scan failed"
    fi

    if ! phoc_shell_hits=$(scan -E 'phoc[^|]*[[:space:]]-S([[:space:]]|$)|phoc[[:space:]]+--shell'); then
        fail "phoc scan failed"
    elif [ -n "$phoc_shell_hits" ]; then
        fail "phoc invoked with shell mode (-S)
$phoc_shell_hits"
    else
        pass "phoc is never started with -S / --shell"
    fi

    if ! onfailure_hits=$(scan 'OnFailure'); then
        fail "OnFailure scan failed"
    elif [ -n "$onfailure_hits" ]; then
        fail "OnFailure= found
$onfailure_hits"
    else
        pass "no OnFailure= directives"
    fi

    if ! debian_hits=$(scan 'Debian GNU/Linux'); then
        fail "Debian GNU/Linux scan failed"
    elif [ -n "$debian_hits" ]; then
        fail "forbidden string 'Debian GNU/Linux' found
$debian_hits"
    else
        pass "no 'Debian GNU/Linux' branding"
    fi
}

check_forbidden_strings "$OVERLAY"

# ---------------------------------------------------------------------------
# 4. shell scripts pass sh -n
# ---------------------------------------------------------------------------

SCRIPTS="
usr/lib/opos/bin/opos-run
usr/lib/opos/bin/opos-placeholder
usr/lib/opos/bin/opos-session
usr/lib/opos/bin/opos-state-mount
"

for rel in $SCRIPTS; do
    path="$OVERLAY/$rel"
    if [ ! -f "$path" ]; then
        fail "syntax check skipped, missing: $rel"
        continue
    fi
    if sh -n "$path"; then
        pass "sh -n: $rel"
    else
        fail "sh -n: $rel"
    fi
done

# SPDX header check (first three lines)
for rel in $SCRIPTS; do
    path="$OVERLAY/$rel"
    [ -f "$path" ] || continue
    if head -n 3 "$path" | grep -q 'SPDX-License-Identifier: GPL-3.0-or-later'; then
        pass "SPDX header: $rel"
    else
        fail "SPDX header missing in first 3 lines: $rel"
    fi
done

# ---------------------------------------------------------------------------
# 5. opos-run honours OPOS_BIN_DIR (placeholder vs real exec)
# ---------------------------------------------------------------------------

WORKDIR=$(mktemp -d "${TMPDIR:-/tmp}/opos-overlay.XXXXXX") || exit 1
trap 'rm -rf "$WORKDIR"' 0
mkdir -p "$WORKDIR/fakebin" "$WORKDIR/realbin" "$WORKDIR/out"

scan_output=$(check_forbidden_strings "$WORKDIR/missing-overlay" 2>&1)
if [ "$(printf '%s\n' "$scan_output" | grep -c '^FAIL: .* scan failed$')" -eq 4 ]; then
    pass "all forbidden-string scans reject a missing scan target"
else
    printf '%s\n' "$scan_output"
    fail "a forbidden-string scan accepted a missing scan target"
fi

printf 'PHOSH\n' > "$WORKDIR/fakebin/uppercase"
scan_output=$(check_forbidden_strings "$WORKDIR/fakebin" 2>&1)
if printf '%s\n' "$scan_output" | grep -q "^FAIL: forbidden string 'phosh'"; then
    pass "phosh scan rejects uppercase references"
else
    printf '%s\n' "$scan_output"
    fail "phosh scan accepted an uppercase reference"
fi

RUN="$OVERLAY/usr/lib/opos/bin/opos-run"
STUB="$WORKDIR/realbin/opos-linkd"

if [ ! -f "$RUN" ]; then
    fail "opos-run behaviour: cannot test, script missing"
else
    # 5a. real binary present -> it is exec'd
    cat > "$STUB" <<'STUB_EOF'
#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
echo REAL "$@"
STUB_EOF
    chmod +x "$STUB"

    out="$WORKDIR/out/real.txt"
    if OPOS_BIN_DIR="$WORKDIR/realbin" sh "$RUN" linkd --test-arg > "$out" 2>&1; then
        if grep -qx 'REAL --test-arg' "$out"; then
            pass "opos-run: execs the real binary from OPOS_BIN_DIR"
        else
            fail "opos-run: real binary present but not exec'd (output: $(tr '\n' ' ' < "$out"))"
        fi
    else
        fail "opos-run: exited non-zero with real binary present (output: $(tr '\n' ' ' < "$out"))"
    fi

    # 5b. real binary missing -> placeholder path is taken
    cat > "$WORKDIR/fakebin/opos-placeholder" <<'STUB_EOF'
#!/bin/sh
[ "$#" -eq 1 ] && [ "$1" = linkd ] || exit 1
printf '%s\n' 'STUB linkd'
STUB_EOF
    chmod +x "$WORKDIR/fakebin/opos-placeholder"
    out2="$WORKDIR/out/placeholder.txt"
    if OPOS_BIN_DIR="$WORKDIR/fakebin" sh "$RUN" linkd > "$out2" 2>&1; then
        if grep -q '^opos-run: PLACEHOLDER opos-linkd ' "$out2" && grep -qx 'STUB linkd' "$out2"; then
            pass "opos-run: takes the placeholder path when the real binary is missing"
        else
            fail "opos-run: placeholder not announced (output: $(tr '\n' ' ' < "$out2"))"
        fi
    else
        fail "opos-run: exited non-zero on the placeholder path (output: $(tr '\n' ' ' < "$out2"))"
    fi
fi

# The session passes one shell command to phoc -E. Redirect only absolute
# runtime paths in a fixture so neither phoc nor the installed kiosk is used.
SESSION_BIN="$WORKDIR/session-bin"
mkdir -p "$SESSION_BIN"
sed -e "s|/usr/lib/opos/bin/|$SESSION_BIN/|g" \
    -e "s|/usr/bin/phoc|$SESSION_BIN/phoc|g" \
    -e 's|/proc/cmdline|/dev/null|g' \
    "$OVERLAY/usr/lib/opos/bin/opos-session" > "$WORKDIR/session"
cat > "$SESSION_BIN/phoc" <<'STUB_EOF'
#!/bin/sh
[ "$#" -eq 2 ] && [ "$1" = -E ] || exit 1
exec sh -c "$2"
STUB_EOF
cat > "$SESSION_BIN/opos-kiosk" <<'STUB_EOF'
#!/bin/sh
[ "$#" -eq 1 ] && [ "$1" = run ] || exit 1
printf 'KIOSK run\n'
STUB_EOF
cat > "$SESSION_BIN/opos-placeholder" <<'STUB_EOF'
#!/bin/sh
[ "$#" -eq 1 ] && [ "$1" = kiosk ] || exit 1
printf 'PLACEHOLDER kiosk\n'
STUB_EOF
chmod +x "$SESSION_BIN"/*
if PATH="$SESSION_BIN:$PATH" sh "$WORKDIR/session" > "$WORKDIR/out/session" 2>&1 &&
    grep -qx 'KIOSK run' "$WORKDIR/out/session"; then
    pass "opos-session: phoc launches the real kiosk with run"
else
    fail "opos-session: real kiosk command did not receive run"
fi
rm "$SESSION_BIN/opos-kiosk"
if PATH="$SESSION_BIN:$PATH" sh "$WORKDIR/session" > "$WORKDIR/out/session" 2>&1 &&
    grep -qx 'PLACEHOLDER kiosk' "$WORKDIR/out/session"; then
    pass "opos-session: placeholder still receives only kiosk"
else
    fail "opos-session: placeholder command changed"
fi

# 6. state setup and unit dependencies
STATE_HELPER="$OVERLAY/usr/lib/opos/bin/opos-state-mount"
STUB_DIR="$WORKDIR/state-bin"
mkdir -p "$STUB_DIR"
cat > "$STUB_DIR/mountpoint" <<'STUB_EOF'
#!/bin/sh
[ "$#" -eq 2 ] && [ "$1" = -q ] &&
    [ "$2" = "$OPOS_STATE_DIR" ] && [ "$STATE_MOUNTED" = yes ]
STUB_EOF
cat > "$STUB_DIR/mount" <<'STUB_EOF'
#!/bin/sh
printf 'mount %s\n' "$*" >> "$STATE_LOG"
[ "$MOUNT_FAIL" = no ]
STUB_EOF
for tool in chown chmod; do
    cat > "$STUB_DIR/$tool" <<'STUB_EOF'
#!/bin/sh
printf '%s %s\n' "${0##*/}" "$*" >> "$STATE_LOG"
STUB_EOF
done
chmod +x "$STUB_DIR"/* || exit 1

check_state() {
    fixture="$WORKDIR/$1"
    state="$fixture/state"
    state_log="$fixture/calls"
    mkdir -p "$fixture" || exit 1
    : > "$state_log" || exit 1

    if PATH="$STUB_DIR:$PATH" OPOS_STATE_DIR="$state" \
        STATE_LOG="$state_log" STATE_MOUNTED="$2" MOUNT_FAIL="$3" \
        sh "$STATE_HELPER" > "$fixture/output" 2>&1; then
        status=0
    else
        status=$?
    fi

    {
        if [ "$2" = no ]; then
            printf '%s\n' "mount -t tmpfs -o nodev,nosuid,noexec,size=256m,mode=0750 tmpfs $state"
        fi
        if [ "$3" = no ]; then
            printf '%s\n' "chown root:opos-linkd $state" "chmod 0750 $state" \
                "chown opos-linkd:opos-linkd $state/history" "chmod 0700 $state/history" \
                "chown root:root $state/models" "chmod 0755 $state/models"
        fi
    } > "$fixture/expected" || exit 1

    if { { [ "$3" = no ] && [ "$status" -eq 0 ]; } ||
         { [ "$3" = yes ] && [ "$status" -ne 0 ]; }; } &&
        diff -u "$fixture/expected" "$state_log"; then
        pass "state helper: $1"
    else
        fail "state helper: $1 (exit $status)"
        cat "$fixture/output"
    fi
}

check_state tmpfs no no
check_state already-mounted yes no
check_state tmpfs-failure no yes

check_requirement() {
    if grep -Fxq "Requires=$2" "$OVERLAY/usr/lib/systemd/system/$1"; then
        pass "$1 requires $2"
    else
        fail "$1 missing Requires=$2"
    fi
}

check_requirement opos-linkd.service opos-state.service
check_requirement opos-kiosk.service opos-state.service
check_requirement opos-kiosk.service lxc@android.service

# ---------------------------------------------------------------------------
# 7. format rules of the shipped configuration
# ---------------------------------------------------------------------------

if sysusers_errors=$(awk '
    /^u / {
        users++
        if ($0 !~ /^u [a-z_][a-z0-9_-]* - "[^"]+" \/[^ ]+ \/[^ ]+$/) {
            print "invalid sysusers line: " $0
            invalid = 1
        }
    }
    END {
        if (!users) print "no sysusers lines beginning with u "
        if (!users || invalid) exit 1
    }
' "$OVERLAY/usr/lib/sysusers.d/opos.conf"); then
    pass "sysusers user lines match the shipped format"
else
    fail "sysusers user line format check failed
$sysusers_errors"
fi

if awk '
    /^[[:space:]]*\[[^]]+\][[:space:]]*$/ {
        section = $0
        gsub(/^[[:space:]]+|[[:space:]]+$/, "", section)
    }
    /^[[:space:]]*StartLimitIntervalSec[[:space:]]*=/ {
        interval++
        if (section != "[Unit]") misplaced = 1
    }
    /^[[:space:]]*StartLimitBurst[[:space:]]*=/ {
        burst++
        if (section != "[Unit]") misplaced = 1
    }
    END { exit !(interval == 1 && burst == 1 && !misplaced) }
' "$OVERLAY/usr/lib/systemd/system/opos-kiosk.service"; then
    pass "opos-kiosk.service has both StartLimit directives exactly once in [Unit]"
else
    fail "opos-kiosk.service must place StartLimitIntervalSec and StartLimitBurst exactly once each in [Unit]"
fi

# ---------------------------------------------------------------------------
# summary
# ---------------------------------------------------------------------------

printf '\n%d passed, %d failed\n' "$PASS_COUNT" "$FAIL_COUNT"

if [ "$FAIL_COUNT" -ne 0 ]; then
    printf 'FAIL\n'
    exit 1
fi

printf 'PASS\n'
exit 0
