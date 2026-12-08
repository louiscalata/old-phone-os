# OPOS OS Image Handoff for Surface Duo

**Pinned boot image decision (Louis, December 8, 2026).** “Keep the USB root
shell for the first RAM test boot only, remove it before any permanent install.”
If the rootfs fails to mount, the pinned image's initramfs leaves an
unauthenticated root telnet shell on the USB cable. See the
[Initramfs root telnet shell section of the persistent install guide](../../../docs/duo-persistent-install.md#initramfs-root-telnet-shell--decided).
Use `--purpose ram-test` for that first host-assisted RAM test, with sign-off
`INITRAMFS_DEBUG_SHELL=enabled-ram-test-only` (or `disabled` if removed).
The default `--purpose persistent` requires `INITRAMFS_DEBUG_SHELL=disabled` and
an image with the shell removed. `boot/check-persistent-image.sh BOOT_IMG
[BOOT_RECORD]` is the persistent-image gate: it requires a shell-free ramdisk
and exactly one supplied or adjacent `BOOT_IMG.boot-record.txt` record. If both
are present they must refer to the same file; missing supplied paths and broken
sidecar links fail. The record must have `purpose=persistent`,
`debug_shell=disabled`, and `boot_img_sha256` and `boot_img_bytes` matching the
inspected image, with no `persistent_install=forbidden`. Duplicate keys, missing
required keys and malformed records fail. RAM-test records forbid persistent
use even when the shell is disabled; a missing record also fails. Packaging
inspects the staged image, writes its bound record, then enforces the gate on
both before publishing. `--report` inspects only the image, independently of
records; its verdict describes raw inspection and never authorizes installation.

### Trust model of the persistent gate

The boot record is plaintext bookkeeping, not a trust root. The gate's decision
rests on fail-closed inspection of the image's own ramdisk and the owner's
sign-off. A shell-free image may be persisted whatever its original purpose
label, once the required persistent record and owner sign-off are in place;
an image containing the shell can never pass. The record binding (sha256,
bytes, purpose, debug_shell) stops accidental misuse, not an adversary who can
edit files. Signed records are out of scope for this increment.

## Artifacts
- `boot.img`, `boot.img.sha256` and `boot.img.boot-record.txt` in an output directory outside the repository, such as `$HOME/opos-artifacts/boot`.
- `opos-rootfs.img`, `packages.manifest` and `SHA256SUMS` in the output directory passed to `packaging/opos-os/build/build-rootfs.sh`. Use a directory outside the repository, such as `$HOME/opos-artifacts/rootfs`.

Route A accepts a pinned local prebuilt boot image. Routes B and C are unavailable pending verified local build inputs.

### Route A sign-off

Save the sign-off as `INPUT.signoff`, where `INPUT` is the boot image path, or
set `OPOS_BOOT_SIGNOFF` to the sign-off file path. Use one `KEY=value` line for
each of these entries:

- `IMAGE_SHA256` identifies the signed-off boot image and must match the pin.
- `ROOTFS_SHA256` identifies the signed-off `opos-rootfs.img`.
- `MODULES_SHA256` identifies the signed-off kernel modules.
- `ROOTFS_MODULES_MATCH=verified` attests that the rootfs and kernel modules match.
- `INITRAMFS_DEBUG_SHELL=disabled` attests that the initramfs debug shell is disabled.
  Only `--purpose ram-test` also accepts `INITRAMFS_DEBUG_SHELL=enabled-ram-test-only`.

Write each SHA-256 as 64 lowercase hex digits.

### Integrity
From the repository root, verify the boot and rootfs artifacts before use and after any interrupted run. Set the boot and rootfs paths below to the output directories used for this build.

```sh
(
    boot_dir="$HOME/opos-artifacts/boot"
    rootfs_dir="$HOME/opos-artifacts/rootfs"
    pinned_boot_sha256=$(awk '
        /^A_SHA256=/ {
            value = substr($0, length("A_SHA256=") + 1)
            sub(/[[:space:]]+#.*/, "", value)
            sub(/[[:space:]]+$/, "", value)
            count++
        }
        END { if (count != 1) exit 1; print value }
    ' packaging/opos-os/boot/boot.pins) &&
    rootfs_checksums=$(CDPATH='' cd -- "$rootfs_dir" && sha256sum opos-rootfs.img packages.manifest) &&
    (
        CDPATH='' cd -- "$rootfs_dir" &&
        printf '%s\n' "$rootfs_checksums" | cmp SHA256SUMS -
    ) &&
    CDPATH='' cd -- "$boot_dir" &&
    boot_checksum=$(sha256sum boot.img) &&
    boot_bytes=$(wc -c < boot.img) &&
    boot_bytes=$((boot_bytes)) &&
    [ "${boot_checksum%% *}" = "$pinned_boot_sha256" ] &&
    [ "$(cat boot.img.sha256)" = "$boot_checksum" ] &&
    grep -Fxq 'boot_img=boot.img' boot.img.boot-record.txt &&
    grep -Fxq "boot_img_sha256=${boot_checksum%% *}" boot.img.boot-record.txt &&
    grep -Fxq "boot_img_bytes=$boot_bytes" boot.img.boot-record.txt &&
    grep -Fxq 'flashed=no' boot.img.boot-record.txt &&
    recorded_rootfs_checksum=$(grep '^rootfs_sha256=' boot.img.boot-record.txt) &&
    [ "$recorded_rootfs_checksum" = "rootfs_sha256=${rootfs_checksums%% *}" ] &&
    printf '%s\n' "$boot_checksum"
)
```

Compare the image checksums against the build manifest / release notes. If a check fails or a checksum differs, stop before booting.

Boot size constraint: boot_a and boot_b are each 96 MiB (100663296 bytes). The boot.img file must be <= 100663296 bytes — fail otherwise and print the exact byte size.

## First boot and recovery

Follow [OPOS first RAM boot - gated runbook (v12)](RAM-BOOT-RUNBOOK.md).
First boot is a host-assisted RAM boot, approved by Louis once the backup is
re-verified at window time. Surface Duo Bot sets the window when the image and
runbook are ready. This approval covers only `fastboot boot boot.img`, with no
persistent writes. Stop at the first failed gate. If backup verification needs
a new boot, stop and have Surface Duo Bot resolve that prerequisite with Louis
before any recovery boot.

Microsoft's recovery image was SKIPPED by Louis on December 5, 2026 ("the backup
is enough"). The verified backup is the gate: re-check the manifest and all
listed partitions in `%USERPROFILE%\duo-backup\20261205-2009\`.
The recorded manifest SHA-256 is `f0a4bfbe...1444`; obtain the full value from
the manifest file itself and verify it against the folder at window time.
Real fastboot getvar showed `unlocked=yes`; re-check it and record the observed
active slot immediately before the RAM boot, without changing slots.

Copying `opos-rootfs.img` to `/userdata/rootfs.img` is a destructive userdata
write: obtain the owner's explicit approval for the specific window and for
the destructive userdata write. It is a separate prerequisite, not covered by
the RAM-boot approval. Re-verify rootfs identity against `SHA256SUMS` and its
match to the pinned boot files before the window.

For this first RAM test, use `--purpose ram-test` with sign-off
`INITRAMFS_DEBUG_SHELL=enabled-ram-test-only`. While enabled, connect USB only to
a trusted host, permit no other network exposure, and unplug when done.
The CI artifact's `debug_shell=present` and persistent checker
`verdict=forbidden` are expected for this RAM test and show the gate works.
Keep boot slots untouched during this increment. A persistent install requires
a restore rehearsal, a separate explicit yes from Louis, a shell-free image,
sign-off `INITRAMFS_DEBUG_SHELL=disabled`, and a passing
`boot/check-persistent-image.sh`. Any later persistent writes use only fastbootd
or `dd` from running Linux under that separate approval.

Keep the recovery plan on screen: accidental stock Android boot over OPOS
userdata, bootloader control block (BCB) recovery, and a wedged slot must all be
covered. No slot flags or BCB writes are authorized here. Return physically to
Boot Select using the Power plus Volume-down path in
[Duo USB install, Button steps](../../../docs/duo-usb-install.md#button-steps);
never use `reboot` or `systemctl reboot` from RAM-booted OPOS.

## First-boot layout
- For first boot, copy `opos-rootfs.img` to `/userdata/rootfs.img`.
- The integration image uses volatile state. Persistent history and on-device model placement remain pending under ADR §7.
