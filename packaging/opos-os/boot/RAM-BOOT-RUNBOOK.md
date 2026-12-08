# OPOS first RAM boot - gated runbook (v12)

> **SUPERSEDED.** The single canonical first-boot runbook is `tools/opos-duo/RUNBOOK-FIRST-BOOT.md` (Bot 4, PR #347, branch `opos/opos-duo-tool`). This file is kept only as the gate-mapping record below.

> **DRAFT - GATED HANDOFF. No device work done for this runbook.**
> Device gates and this image's device results are NOT_RUN until recorded.
> Surface Duo Bot owns the device and runs the later window with Louis.

Louis approved the first RAM boot once the backup is verified again at window
time. This covers only `fastboot boot boot.img`, with no persistent writes.
Surface Duo Bot sets the window when the image and this runbook are ready.
Keep a private, dated window record with each gate's evidence and signers;
this draft is not a completed gate record. Stop at the first failure.

Microsoft's recovery image was SKIPPED by Louis on December 5, 2026:
"the backup is enough". The verified backup is the gate, not a recovery-image
download. Backup folder: `%USERPROFILE%\duo-backup\20261205-2009\`.
Recorded manifest SHA-256: `f0a4bfbe...1444`. The full value is in the manifest
file itself; Surface Duo Bot must resolve it and verify the folder again.
The abbreviated value is a locator, never a sufficient checksum comparison.
Real fastboot getvar showed `unlocked=yes`; re-read it during this window.

## Gate table

All rows start NOT_RUN. A missing, ambiguous, stale, or failed check is a STOP.
"Record" below means the private window record, without secrets or identifiers.

| Gate | What | How to verify (command or file) | Who signs | Stop condition |
|---|---|---|---|---|
| G0 | Owner approval on file | Record Louis's backup-gated RAM-boot approval, its scope, and the selected image identity; confirm no persistent-write authority is inferred. | Louis; Surface Duo Bot records it | Approval missing, scope unclear, or any write proposed under it. |
| G1 | Verified backup | Re-check the manifest in `%USERPROFILE%\duo-backup\20261205-2009\` using the backup procedure below; account for every listed partition file, hash, and recorded size. | Surface Duo Bot verifies; Louis acknowledges | Missing file, unresolved full digest, mismatch, incomplete inventory, or a new boot needed to verify. |
| G2 | Unlocked and observed slot | Read-only `fastboot getvar unlocked` and `fastboot getvar current-slot`; record `unlocked=yes` and the actual slot. Repeat immediately before boot. | Surface Duo Bot | Failed/ambiguous query, unlocked other than yes, unexpected slot or slot change. Never change slot to pass. |
| G3 | Boot identity, size, purpose, sign-off | Run HANDOFF Integrity and the boot checks below; review `boot.img.boot-record.txt`, `boot.pins`, and Route A sign-off. Require `purpose=ram-test` and `INITRAMFS_DEBUG_SHELL=enabled-ram-test-only`. | Surface Duo Bot; Louis owns sign-off | Hash/record mismatch, missing/duplicate fields, oversized image, wrong purpose/sign-off, or unknown inspection result. |
| G4 | Rootfs identity and placement evidence | Re-check `opos-rootfs.img` and `packages.manifest` against `SHA256SUMS`; match boot record and sign-off. Read the separately approved placement receipt for `/userdata/rootfs.img`. | Surface Duo Bot; Louis approves any separate userdata work | Identity mismatch, missing placement verification, or destructive userdata approval absent. |
| G5 | Recovery plan on screen | Open the recovery section below and `docs/duo-usb-install.md#button-steps`; cover accidental Android start, BCB recovery, and a wedged slot. | Surface Duo Bot and Louis | Physical exit not understood/available, or recovery would require an unapproved write. |
| G6 | Window and presence | Record start/end times, default 90 minutes, set by Surface Duo Bot once image/runbook are ready; Louis present at device throughout by default. | Surface Duo Bot and Louis | No set window, Louis absent without an explicit override, or insufficient time to exit safely. |
| G7 | Shell exposure contained | Complete the trusted-host USB checklist below before boot. | Surface Duo Bot and Louis | Untrusted host, any other network exposure, or no agreed disconnect at end. |
| G8 | Abort authority and criteria | Read the abort criteria below aloud; either Louis or Surface Duo Bot can call STOP. Record both acknowledgements. | Surface Duo Bot and Louis | Either calls STOP, any gate fails, or any listed abort condition occurs. |

## Backup verification (G1, host reads only)

Use PowerShell on the backup PC. Identify the actual manifest filename from
the backup folder; it is not specified here and must not be guessed.
The following reads the manifest hash; it does not read or write a device:

```powershell
$backup = Join-Path $env:USERPROFILE 'duo-backup\20261205-2009'
$manifest = Join-Path $backup (Read-Host 'Actual manifest filename in backup folder')
Get-FileHash -Algorithm SHA256 -LiteralPath $manifest
```

Compare all 64 hex digits with the full recorded manifest digest, resolving
`f0a4bfbe...1444` from the manifest's recorded evidence. Do not compare only the
prefix/suffix or use a newly computed digest as its own expected value.
If the manifest's digest field describes another object or leaves unclear which
bytes it hashes, STOP and resolve that evidence with Louis; do not invent a
self-hash convention. Retain the full comparison privately.

Read the manifest and account for every partition entry against this folder.
For each listed file, use its exact relative path and these read-only commands:

```powershell
$part = Join-Path $backup (Read-Host 'Partition file path from manifest')
Get-Item -LiteralPath $part | Select-Object Length
Get-FileHash -Algorithm SHA256 -LiteralPath $part
```

Check each computed hash against the manifest and each size where recorded.
Require every listed partition file to be present, readable, and nonempty;
record matched entry count versus total manifest entries, with zero missing.
Unlisted files do not substitute for missing entries. No backup or restore is
performed here. If verification needs a recovery boot, STOP and return that
prerequisite to Surface Duo Bot and Louis outside this runbook.

## Artifact verification (G3 and G4, host reads only)

Run from the repository root in a host shell with `sha256sum` and `wc`.
Set paths to the actual prepared artifact directories. The following is the
existing [HANDOFF Integrity](HANDOFF.md#integrity) verification block:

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

Require exit 0. Independently print the boot hash, exact byte size and headroom,
and fail if the image exceeds boot_a/boot_b: 96 MiB = 100663296 bytes each.

```sh
(
    boot_dir="$HOME/opos-artifacts/boot"
    cd -- "$boot_dir" &&
    sha256sum boot.img &&
    boot_bytes=$(wc -c < boot.img) &&
    boot_bytes=$((boot_bytes)) &&
    printf 'boot.img bytes=%s; limit=100663296; headroom=%s\n' \
        "$boot_bytes" "$((100663296 - boot_bytes))" &&
    [ "$boot_bytes" -gt 0 ] && [ "$boot_bytes" -le 100663296 ] &&
    grep -Fxq 'purpose=ram-test' boot.img.boot-record.txt &&
    grep -Fxq 'debug_shell=enabled-ram-test-only' boot.img.boot-record.txt &&
    grep -Fxq 'persistent_install=forbidden' boot.img.boot-record.txt
)
```

Inspect the record for exactly one of each required key; grep presence alone
does not reject duplicates. Check [Route A sign-off](HANDOFF.md#route-a-sign-off)
at `INPUT.signoff` or `OPOS_BOOT_SIGNOFF`: image/rootfs hashes must match these
artifacts, modules hash must match the prepared modules, and
`ROOTFS_MODULES_MATCH=verified` must be supported by the build evidence.
Require `INITRAMFS_DEBUG_SHELL=enabled-ram-test-only` and build purpose
`--purpose ram-test`. Missing, duplicate, or contradictory fields stop G3.

Read-only inspection, from the repository root with the actual boot path:

```sh
bash packaging/opos-os/boot/check-persistent-image.sh --report "$HOME/opos-artifacts/boot/boot.img"
```

The CI build artifact has `debug_shell=present`; the persistent checker reports
`verdict=forbidden`. This is EXPECTED for this RAM test and proves the persistent
gate works. `--report` is inspection only: its exit status does not grant a
persistent install. Require the actual report to match; `debug_shell=unknown`,
inspection failures, or unexplained output stop the window.

Observed in CI at that time; recompute at window time:

| Evidence | Historical observation |
|---|---|
| Kernel workflow run | `48139131132` |
| Commit | `8ce7df7` |
| Artifact | `opos-kernel-8ce7df75de047fb985fde63656ee98a6339b72cd` |
| boot.img bytes | `34074624` |
| Headroom to 100663296 | `66588672` bytes |
| boot.img SHA-256 | `db19bc0ff4df7908b8bd76d8bea2e1371da5fe5fcecaddf36d0295bb6945c5f6` |

These are brief-supplied CI observations, not measurements made by this draft
or proof of a device boot. Changed bytes require reconciled pins and sign-off.

Rootfs identity must be re-verified against `SHA256SUMS` before the window and
again at window time using Integrity above. The required first-boot placement
is `opos-rootfs.img` copied to `/userdata/rootfs.img`. This is a destructive
userdata write: it needs the owner's explicit approval for the specific window
and the destructive userdata write. RAM-boot approval does not cover it.
Surface Duo Bot must bring a separate approved placement receipt matching the
verified rootfs hash and byte size. If absent, STOP; no placement commands or
formatting steps are authorized by this runbook.

## Recovery, exposure, and abort checklist (G5-G8)

- [ ] Recovery plan on screen covers accidental stock Android boot over OPOS
  userdata: stop, physically return to Boot Select, preserve observations, and
  hand any restore to a separately approved plan. Do not continue into Android.
- [ ] BCB recovery and a wedged slot: use the physical return below, then STOP.
  No BCB/misc edits, slot changes, recovery boot, or retry is authorized here.
  If physical return fails, Louis and Surface Duo Bot end this attempt and
  resolve a separate recovery plan; this runbook promises no successful rescue.
- [ ] While the shell is enabled: USB cable to a trusted host only, no other
  network exposure (including host forwarding/bridging), unplug when done.
- [ ] Either Louis or Surface Duo Bot calls STOP at the first failure; both
  acknowledge that no automatic retry or improvised repair is allowed.
- [ ] Abort for any failed gate, hash/size drift, unexpected slot, query error,
  crash, boot error, unexpected Android/recovery screen, lost USB control,
  uncontained shell exposure, unsafe heat/power/cable state, or owner STOP.
- [ ] Confirm battery at least 20 percent per the button-step guide; unknown
  or lower battery stops the attempt. Record how it was checked.
- [ ] Agree a boot-observation timeout before starting (default five minutes
  without progress); reserve time for physical exit within the 90-minute window.
  Stop at that timeout or window end, or if Louis leaves without an override.

## Steps for the window

All steps are read-only until the final host `fastboot boot`; no device writes
are included. Stop at first failure. Commands here are for the later approved
window only, never for execution while editing or reviewing this document.

1. Surface Duo Bot opens the record, confirms G0 and G6 with Louis, and reads
   the NEVER box and abort criteria. Expected: scope, window and STOP authority
   understood; separate rootfs-placement approval/receipt already available.
2. Re-verify G1 on the backup PC. Expected: full manifest digest matches and
   every listed partition is present and verified. Record G1 or STOP.
3. Re-run Integrity, size, record, sign-off, shell inspection, and rootfs
   verification for G3/G4. Expected: all comparisons pass, positive size at or
   below 100663296, RAM-test purpose, and expected forbidden persistent verdict.
4. Confirm G5/G7/G8, the trusted host, battery, recovery screen instructions,
   and timeout. Expected: all checkboxes complete; device in Boot Select
   (bootloader/fastboot mode), not fastbootd. Use physical buttons if needed.
5. On the host, run `fastboot getvar unlocked`, then
   `fastboot getvar current-slot`. Expected: successful unambiguous `yes` and
   the observed slot matching G2's record. Record the slot without changing it.
   Do not use `getvar all`; keep device identifiers out of the notes.
6. Surface Duo Bot confirms G0-G8 signed for these exact bytes, with Louis
   present. From the verified boot directory, run `fastboot boot boot.img`
   once. Expected: successful host transfer/start and observable Linux boot
   progress. Any failure or crash ends the attempt; no retry or slot repair.

## Post-boot capture and ending the window

Record times, host command result, boot hash/bytes, observed slot, kernel/rootfs
identity if readable, visible boot progress, mount outcome, and display/input
observations. Capture sanitized serial-console/log notes only if available;
"serial" here means console output, not a device identifier. No serial numbers,
keys, IPs, secrets, or raw private logs belong in the repository. Mark anything
not observed NOT_RUN. A root shell or a mounted rootfs is not full acceptance.

End on success, timeout, or STOP by physically returning to Boot Select using
[Duo USB install, Button steps](../../../docs/duo-usb-install.md#button-steps):
hold Power about 20 seconds until dark, holding through any flash; with USB
connected hold Volume-down first, then Power through the logo and orange
warning; release Power at the screen change, hold Volume-down until Boot Select.
Never press Power alone at the orange warning or select Start, Recovery Mode,
or Factory data reset. Use only that physical-button subsection of the
historical guide; its software-reboot and write recipes are not authorized here.
Record the observed exit state, unplug USB when done, and close the window.
If return fails, record that failure and use the separate recovery escalation.

## Persistent install: NOT part of this runbook

Requires a restore rehearsal, then a SEPARATE explicit yes from Louis.
Remove the debug shell first: Louis decided December 8, 10:26 AM, "Keep the USB
root shell for the first RAM test boot only, remove it before any permanent
install." Require a newly verified persistent image, `purpose=persistent`,
record `debug_shell=disabled`, and sign-off `INITRAMFS_DEBUG_SHELL=disabled`.
`boot/check-persistent-image.sh BOOT_IMG BOOT_RECORD` (under `packaging/opos-os/`)
must pass without `--report`; a persistent image with the shell fails build/CI.
Raw inspection calls a removed shell `debug_shell=absent`; the record/sign-off
use `disabled`. Only fastbootd or `dd` from running Linux may perform separately
approved persistent writes. Never flash boot slots from this increment.

> **NEVER - applies to this entire runbook**
>
> no flashing lock / `fastboot flashing lock`; no avb_custom_key; no sgdisk or any partition-table edit; no slot flags (set_active, slot switching) ; no vbmeta flashing/erasing/disabling-verity writes; no writes to boot_a/boot_b; never `reboot` / `systemctl reboot` from RAM-booted OPOS (return physically to Boot Select / hold the power+vol-down path described in docs/duo-usb-install.md).

## DEFAULTS - open owner questions

- Telnet A/B - DEFAULT (override by Louis): option A for the RAM-test boot
  image keeps the shell; option B for a persistent image removes it.
- image.json - DEFAULT (override by Louis): format 2 for this minimal image;
  see [Image manifest formats](../IMAGE-JSON.md). A change requires compatible
  verifier/build evidence before G4; a default does not waive verification.
- Window length - DEFAULT (override by Louis): 90 minutes with the abort
  criteria above; Surface Duo Bot sets the actual start/end when ready.
- Who is on hand - DEFAULT (override by Louis): Louis present at the device
  for the whole window, with Surface Duo Bot operating and recording gates.

## Known caveats

- Mixed Debian/Droidian package pins are untested on device.
- `opos-linkd` in the image is a placeholder pending #333 integration.
- Settings binary pins are UNSET; install path `/usr/libexec/opos/opos-settings`.
- Kiosk binary is pinned from CI artifact `opos-shell-aarch64-linux`, which
  expires 2026-12-22. Re-check local availability/identity before scheduling.
- Droidian archive key expires about January 2027; re-check before a later build.

## Gate mapping to the canonical runbook (tools/opos-duo/RUNBOOK-FIRST-BOOT.md)

| Gate | Canonical runbook section |
|---|---|
| G0 | A4 (approvals table, section 0.2) |
| G1 | Gate B (section 2) |
| G2 | step 0 / section 3 bootloader truth |
| G3 | U3/U4 plan-boot size gates |
| G4 | U6 userdata preparation |
| G5 | sections 6 and 7 |
| G6 | not present in canonical runbook (no window/presence gate) |
| G7 | not present in canonical runbook (no USB-host exposure checklist) |
| G8 | U8 / section 6.3 (one attempt per image, no retry) |
