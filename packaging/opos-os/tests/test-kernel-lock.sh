#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
KERNEL_DIR=$SCRIPT_DIR/../kernel
T=$(mktemp -d)
trap 'rm -rf -- "$T"' EXIT
T=$(CDPATH='' cd -- "$T" && pwd -P)
mkdir -- "$T/bin"
cp -- "$KERNEL_DIR/build-kernel.sh" "$KERNEL_DIR/kernel.lock" "$T/"
cat >"$T/bin/docker" <<'STUB'
#!/usr/bin/env bash
exit 1
STUB
cat >"$T/bin/git" <<'STUB'
#!/usr/bin/env bash
touch "$OPOS_TEST_GIT_CALLED"
exit 99
STUB
chmod +x "$T/bin/docker" "$T/bin/git"
export OPOS_TEST_GIT_CALLED="$T/git-called"
export PATH="$T/bin:$PATH"

expect_failure() {
    local output=$1 expected=$2 status
    if bash "$T/build-kernel.sh" "$output" >"$T/result" 2>&1; then
        status=$?
    else
        status=$?
    fi
    if [ -e "$OPOS_TEST_GIT_CALLED" ]; then
        printf 'Git ran during refusal for %s\n' "$output" >&2
        exit 1
    fi
    if [ "$status" -eq 0 ] || ! grep -Fq -- "$expected" "$T/result"; then
        printf 'Expected nonzero exit mentioning %s, got %s\n' "$expected" "$status" >&2
        cat -- "$T/result" >&2
        exit 1
    fi
}

expect_pin_failure() {
    local output=$1 expected=$2
    # Existing parents isolate pin validation from missing-parent handling.
    mkdir -- "$output"
    expect_failure "$output" "$expected"
    if [ -e "$output/src" ]; then
        printf 'Pin validation created %s/src\n' "$output" >&2
        exit 1
    fi
}

expect_failure "$T/a/b/out" "docker daemon not reachable"
if [ ! -d "$T/a/b/out/logs" ]; then
    printf 'Missing logs directory under %s/a/b/out\n' "$T" >&2
    exit 1
fi

grep '^KERNEL_COMMIT=' "$KERNEL_DIR/kernel.lock" >>"$T/kernel.lock"
expect_pin_failure "$T/duplicate" "pin KERNEL_COMMIT missing or duplicated in $T/kernel.lock"

sed 's/^KERNEL_COMMIT=.*/KERNEL_COMMIT=UNSET/' "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
expect_pin_failure "$T/unset" "pin KERNEL_COMMIT is empty or UNSET"

sed 's/^KERNEL_REPO=.*/KERNEL_REPO=/' "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
expect_pin_failure "$T/empty" "pin KERNEL_REPO is empty or UNSET"

sed '/^PORT_COMMIT=/d' "$KERNEL_DIR/kernel.lock" >"$T/kernel.lock"
expect_pin_failure "$T/missing" "pin PORT_COMMIT missing or duplicated in $T/kernel.lock"

printf 'Passed 5 kernel lock cases\n'
