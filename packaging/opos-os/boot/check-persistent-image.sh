#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
# --report inspects only image bytes; its success never authorizes installation.
# Without --report, Python also requires one record bound to those bytes.
report=no
for arg in "$@"; do
    [ "$arg" != --report ] || report=yes
done
status=0
python3 -I "$script_dir/boot-image.py" gate "$@" || status=$?
if [ "$report" = yes ] && [ "$status" -ne 0 ]; then
    printf 'debug_shell=unknown\nverdict=forbidden\nreason=inspection process failed (exit %s)\n' "$status"
    exit 0
fi
exit "$status"
