<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# opos-duo

`opos-duo` is a host-side Rust tool for backing up, verifying, and restoring a first-generation Surface Duo before its first OPOS boot. It uses Rust `std` only and has no dependencies.

It can also print, but never execute, a first-boot plan. The operator procedure is [RUNBOOK-FIRST-BOOT.md](RUNBOOK-FIRST-BOOT.md).

## Build and test

From `tools/opos-duo`:

```sh
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline
```

Tests use a mock runner and temporary directories. No device is needed or touched.

## Safety

Dry run is the default. Device calls require `--execute` plus `--allow-fastboot` or `--allow-device-writes` as applicable. Writes additionally require a verified-backup-manifest token: `ZERO-MISC-<12 hex>` or `RESTORE-<targets>-<12 hex>`.

The tool never reboots, unlocks, or locks a device. It has no `flash`, `erase`, `set-active`, or `reboot` subcommand. A Microsoft recovery image is not required; the verified backup manifest is the gate.

There is no override for: bootloader lock/unlock operations; `avb_custom_key` writes or erases; writes to `vbmeta`, `vbmeta_system_*`, or `xbl_config_*`; verity/verification disabling; GPT or slot-flag edits; or flash/erase of `xbl*`, `abl*`, `tz`, `hyp`, `aop`, `keymaster`, `devinfo`, `persist`, `modemst*`, `fsg`, `fsc`, or `sfpd`. `set_active` and `--set-active=...` are hard-blocked too: if `current-slot` is `b`, stop and report; the tool and the runbook never change the slot.

Writes are image-size-only: `dd` without an explicit count is refused. Each image must match that exact partition's manifest size; slots `a` and `b` are separate. Unknown size refuses.

`stage` verifies `boot.img` and `opos-rootfs.img` (size and sha256) against a required `--pin` file (see `pins/first-ram-boot.pin`) and the boot record. Dry run is the default; with `--execute --allow-device-writes --ack-userdata-wipe` and its `STAGE-<12 hex>` token its only device write is `adb push` of the rootfs to `/data/rootfs.img` from recovery, followed by an on-device size and sha256 check. It first checks that `/data` is a mounted block device (`cat /proc/mounts`), and the runner allows that `adb push` only for `stage` (`allow_rootfs_push`). It never writes a partition, reboots, formats userdata or runs `fastboot boot`. The backup directory is optional for `stage`: if supplied, its dump check is informational only and never refuses. `stage` still requires `--serial <SERIAL>` to equal the expected serial read from the local environment variable `OPOS_DUO_EXPECTED_SERIAL` (never stored in the repo). With `--execute` it also checks that `adb devices` lists exactly one connected device whose serial equals `--serial`, before the push.

`restore` supports only `boot_a`, `boot_b`, `dtbo_a`, and `dtbo_b`, after re-hashing the verified backup. `vbmeta` restore is blocked.

`plan-boot` is plan-only. It stops for a shipped `vbmeta` file (any file, symlink or directory named `vbmeta*`, found by a recursive `--image-dir` scan, including a kernel package's `boot/vbmeta.img-<version>`) or a required AVB/verity flag, refuses `boot_b` and `dtbo_b`, and requires `--max-download-size`. First boot is RAM boot or a `boot_a`/`dtbo_a`-only write through fastbootd or `dd`. Persistent modes require `--debug-shell-removed` (the passwordless USB root shell is only for the first RAM test boot and must be REMOVED, not disabled) `--stock-ram-boot-proven` and `--restore-rehearsed`, all four `boot_a`, `boot_b`, `dtbo_a`, and `dtbo_b` dumps in the mandatory backup manifest with matching size and sha256, and always refuse the debug-shell boot image (known sha256, `--pin`, or its boot record), with no override. Nothing in this tool writes vbmeta, and `fastboot set_active` is hard-blocked (slot-flag changes are on the never-list).

`zero-misc` performs one counted 2 KiB `dd`, is token-gated, re-reads afterward, and is never retried. Dry run makes no device calls.

Known review limits: host-file TOCTOU between hashing and use in `validate` (including symlinks), and restore fastbootd mode. `dd` mode re-checks SHA-256 on the device. Runner `df` parsing is POSIX-only; Windows hosts should use `--skip-space-check` after a manual free-space check.

## Commands

```text
opos-duo: host-side Surface Duo backup and restore
Usage: opos-duo COMMAND [OPTIONS]

Commands:
help | --help | (no args)
backup --out DIR [--transport adb-su|fastboot-fetch] [--serial S] [--execute] [--allow-fastboot] [--extended] [--include-super] [--include-userdata] [--ram-boot] [--skip-space-check]
verify --dir DIR [--manifest FILE] [--extended] [--require-recovery]
attach-recovery --dir DIR --file recovery/<name> [--manifest FILE]
misc-check --dir DIR [--manifest FILE]
zero-misc --dir DIR [--manifest FILE] [--serial S] [--root-mode su|recovery] [--execute] [--allow-device-writes] [--confirm TOKEN]
bootloader-truth [--serial S] [--execute] [--allow-fastboot]
restore --dir DIR [--manifest FILE] [--serial S] --targets boot_a[,dtbo_a,...] --mode fastbootd|dd [--su] [--execute] [--allow-fastboot] [--allow-device-writes] [--confirm TOKEN]
plan-boot [--backup DIR] [--manifest FILE] --mode ram|fastbootd|dd --boot-image FILE [--dtbo-image FILE] [--rootfs-image FILE] [--image-dir DIR] [--flag TEXT]... [--userdata-size BYTES] [--ack-userdata-wipe] [--max-download-size BYTES] [--pin FILE] [--debug-shell-removed] [--restore-rehearsed] [--stock-ram-boot-proven]
stage [--dir DIR] [--manifest FILE] --pin FILE --boot-image FILE --rootfs-image FILE [--boot-record FILE] --userdata-size BYTES --ack-userdata-wipe --serial S [--execute] [--allow-device-writes] [--confirm TOKEN]

Dry run is the default for every device command: without --execute there are no device calls.
Backup reads only. Fastboot access also requires --allow-fastboot.
Only zero-misc, restore and stage write to the device; execution requires --allow-device-writes and the matching --confirm token.
Restore targets are limited to boot_a, boot_b, dtbo_a and dtbo_b; vbmeta restore is BLOCKED.
plan-boot is always a plan, never executed; first-boot writes target boot_a and dtbo_a only.
The passwordless USB root shell is accepted for the first RAM test boot only; persistent plan-boot modes require image sign-off that it is REMOVED (not disabled), then --debug-shell-removed.
Persistent plan-boot modes also refuse the debug-shell boot image (known hash, --pin, or its boot record; no override) and need --stock-ram-boot-proven (a RAM boot of the stock boot image came up, no writes), all four hash-verified boot_a, boot_b, dtbo_a and dtbo_b dumps in the mandatory backup, and --restore-rehearsed after the restore rehearsal and a separate yes from Louis. The --backup DIR option is optional for --mode ram only.
stage verifies boot.img and opos-rootfs.img (size and sha256) against the required --pin file and the boot record; its only device write is adb push of the rootfs to /data/rootfs.img from recovery, then an on-device size and sha256 check. It never reboots, never formats userdata and never runs fastboot boot. boot.img is for the RAM test boot only.
The tool never reboots the device. For bootloader-truth, an operator handles rebooting after Louis's yes.
Nothing in this tool unlocks or locks the bootloader.
There is no unlock, lock, flash, erase, set-active or reboot subcommand.
A Microsoft recovery image is optional: the verified backup is the gate.
verify, attach-recovery and misc-check operate on host files; attach-recovery updates the manifest.
Defaults: backup transport adb-su, capture mode live; zero-misc root mode recovery.
The default manifest is DIR/manifest.json; an explicit --manifest FILE is used as supplied.
plan-boot requires a known --max-download-size BYTES; omission leaves it unknown and refuses the plan.
Serial selectors are redacted as <SERIAL> in output.
```
