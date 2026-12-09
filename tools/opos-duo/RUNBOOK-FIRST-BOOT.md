<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# OPOS on Surface Duo 1: backup, verify, truth, first-boot runbook

Audience: Surface Duo Bot (owns the device) and PC Worker 2 (runs PC/adb/fastboot). The host tool is `opos-duo` (Rust, std only, `tools/opos-duo/`). The tool runs on the host, never on the Duo. Whoever runs a command here is the operator; the tool author never touched a device.

Status of this file: FINAL for Surface Duo Bot (Dec 8, 2026). Tool source: this directory (`tools/opos-duo`); the pull request and head SHA are recorded in the operator's copy of this runbook. Commands marked [tool] are implemented by the `opos-duo` crate in the same PR (dry run is the default for every one of them; they only touch the device with `--execute`). Commands marked [raw] are plain adb/fastboot lines the operator types. Expected outputs are shapes, not guarantees: if a line differs, that is a STOP, not a retry. Research cited as "R§" is `opos-research/opos-duo-os-research.md`; "SAFETY" is `raw/SAFETY.md`; "BLF" is `raw/bootloader-facts.md`. Amended Dec 9, 2026 (follow-up PR, draft): the dumps are required before a permanent install, not for the RAM test boot.

## 0. Why this is careful

Duo 1 has NO public EDL rescue. A bad write to the boot LUN is a permanent brick (R§0.3, BLF "Recovery options that do NOT exist"). Every rule below exists because of that. When anything is unexpected: STOP, write down the exact output, hand it to Surface Duo Bot. Never "try once more".

### 0.1 Never list (hard-blocked in code by `safety`, and never done by hand either)

- `fastboot flashing lock`, `flashing lock_critical` (the brick cause in the brick record: BLF "Never"); also `flashing unlock` (not needed, hard-blocked in the tool).
- Setting `avb_custom_key`. Writing `vbmeta`, `vbmeta_system` (either slot). `--disable-verity` / `--disable-verification`.
- Any edit of the GPT or slot flags on the boot LUN (`sgdisk`, `sfdisk`, `qbootctl`, hand-written slot flags). This includes `fastboot set_active` and `--set-active=...`: never run, never suggested, hard-blocked in the tool. On any slot problem (`current-slot` is `b`, a slot that rejects boots, both slots failing) the answer is STOP and escalate to Louis: there is no recovery step in this runbook or tool.
- **Writing `vbmeta_system_a/b` or `xbl_config_a/b`** (on this unit the _b copies are larger than the _a copies; hard rule from the 8:16 PM read).
- Raw-dd of a whole partition: write by image size only, with an explicit size; size-check every image against its own target partition before any write.
- `fastboot flash`/`erase` of the boot chain, `dtbo` (except the rollback restore of section 7), `xbl*`, `abl*`, `tz`, `hyp`, `aop`, `keymaster`, `devinfo`, `persist`, `modemst*`, `fsg`, `fsc`, `sfpd` and the rest of the never-write list in `duo-dossier/15` and `duo-backup-plan-20261205.md`.
- Auto-repairing `misc` (zeroing it is its own gated step, section 6). Restoring an old `metadata` image onto changed userdata (breaks FBE). Flipping slots as a "shortcut".
- Cycling lock/unlock. Re-trying a crashed image.
- Logging, pasting or committing a serial, IMEI or any image.

### 0.2 Approvals (each needs its own Louis yes; the tool also needs its own flag)

| Gate | What it allows | Who asks | Tool flag |
|---|---|---|---|
| A1 | Partition-image backup with root reads (full backup: taken and verified, 102 files) | Surface Duo Bot | `backup --execute` |
| A2 | Reboot to the bootloader for READ-ONLY getvars (section 3). Granted and done at 8:16 PM PST; any later reboot needs its own yes. | Surface Duo Bot asks Louis | `bootloader-truth --execute --allow-fastboot` |
| A3 | (none) there is no unlock step: the unit is already unlocked | n/a | no tool command exists |
| A4 | First OPOS boot, exactly one of: a RAM boot (`fastboot boot`, no write), or a boot/dtbo-ONLY write via fastbootd or dd (persistent: this is A5). The passwordless USB root telnet shell is accepted for the first RAM test boot only; it must be REMOVED before any permanent install (Louis: "remove it before any permanent install"). Userdata preparation (wipe accepted for first boot: Louis's 8:04 PM scope). | Surface Duo Bot confirms the scope still stands | `plan-boot` (plan only, never executes); `stage` for the rootfs placement (U4a, U6) |
| A5 | A persistent boot/dtbo write (boot_a, dtbo_a only) via fastbootd or dd. Separate approval from Louis. Never touches vbmeta. Image sign-off must state that the passwordless USB root telnet shell is REMOVED (not disabled). The restore rehearsal (section 7.0: all four hash-verified stock boot_a, boot_b, dtbo_a and dtbo_b dumps on hand, a proven RAM boot of the stock boot image, then the restore dry run) must be done first, and then Louis gives a separate yes. The debug-shell boot image is never eligible. | Surface Duo Bot asks Louis | `plan-boot --mode fastbootd|dd --debug-shell-removed --stock-ram-boot-proven --restore-rehearsed` (plan only; the write itself is typed by the operator from the plan) |

The tool never reboots the device by itself. `adb reboot bootloader` is typed by the operator and only after A2.

## 1. Preconditions (check every time)

1. Battery at least 50 percent for a session, at least 20 percent for any boot attempt; erase commands are refused by the bootloader at very low battery (BLF). Charger attached auto-boots the Duo (SAFETY "parking brake"), so know the charging state.
2. Exactly one Duo attached: `adb devices` shows one `device`.
3. Host has the backup folder, the OPOS images (Bot 3's image set) and a copy of the backup on a second disk.
4. Read `SAFETY.md` section "The three known failure mechanisms" once before starting.

## 2. Backup and verify (gate B: nothing writes before this passes)

Status at 8:16 PM PST: the full backup is taken and verified (102 files). From here on it is called "the verified backup manifest" and lives in `<BACKUP_DIR>`; this runbook never prints its hash. The Microsoft recovery zip is skipped (2.3). Gate B is met when `verify` passes. Sections 2.1 to 2.2 describe how that backup was meant to be taken and are kept for a re-take.

### 2.1 What is possible on this unit

The live unit reports locked/green but runs an Android 16 GSI with Magisk's tmpfs mounted (`/debug_ramdisk`), so the props are NOT proof of anything (backup plan, live inventory). Non-root adb reads only the 12 files of user storage (already pulled in Phase 1). Partition images need root: either `su` on the running Android (`--transport adb-su`) or a RAM-booted recovery. A RAM boot of an unsigned image needs an unlocked bootloader (section 5/6). `fastboot fetch` is the other path and may be refused by a locked bootloader. So:

- If `adb shell su -c "id -u"` prints `0`: use adb-su (this is what the running full backup uses).
- If not: partition images cannot be taken on a locked, non-rooted unit. STOP and report; do not unlock just to back up (unlock wipes userdata, so every backup must be complete BEFORE unlock).

### 2.2 Take it [tool]

```text
opos-duo backup --out <BACKUP_DIR>                       # dry run: prints the plan, zero device calls
opos-duo backup --out <BACKUP_DIR> --execute             # adb-su, required list, reads only
opos-duo backup --out <BACKUP_DIR> --execute --extended  # also the extended list
```

Expected: a plan line per partition, then `OK <name> <bytes> sha256 <64 hex>` per image, `manifest written`, and `RECOVERY IMAGE: not required; the verified backup manifest is the gate (Louis, Dec 5 8:19 PM).` Stop if any partition read returns non-zero, a size is 0, or the space check fails. The tool never writes to the device in `backup`.

On a Windows host, `df` is usually missing, so the space check fails closed. Check free space by hand: image total plus 2 percent plus 64 MiB. Then add `--skip-space-check`.

If PC Worker 2 already took a non-root backup/inventory: it is attached as extra files in the manifest (hash and size recorded); it does not replace partition images.

### 2.3 Microsoft recovery image: NOT required

Louis decided at 8:19 PM PST to skip Microsoft's recovery image: the verified backup is enough. The tool and this runbook do not demand it. (`attach-recovery` and `verify --require-recovery` still exist for anyone who obtains the zip, but nothing depends on them.) Stock-software rollback through Microsoft's zip is therefore not part of the plan; the rollback is section 7.

### 2.4 Verify [tool]

```text
opos-duo verify --dir <BACKUP_DIR> --extended
```

Expected last line: `VERIFIED: <n> images, manifest sha256 <hex>`; exit 0. A `RECOVERY IMAGE: not attached (optional ...)` line is normal. Any `ERROR:` line (hash mismatch, truncated, missing) is a STOP. Warnings (`LiveCaptureOfVolatile`, `ActiveSlotNotA`) are read to Surface Duo Bot, not ignored.

### 2.5 Gate B

All of these must be true or no write step below may start:

- `verify` exits 0 on the verified backup manifest, and that same manifest stays in force for every later step (the tool re-verifies it right before a write and stops if it changed).
- The backup contains `misc`, `boot_a`, `boot_b`, `dtbo_a`, `dtbo_b` and `vbmeta_a/b` (vbmeta is backed up and verified; restoring it is BLOCKED, see section 7). `opos-duo misc-check --dir <BACKUP_DIR>` prints a state (Clean or ParkingBrake is normal; see section 6 for Poisoned).
- The backup exists in a second location.

## 3. Step 0: bootloader truth (DONE once; read-only; its own Louis yes each time the phone is rebooted)

Why: the lock decision comes from the bootloader, never from Android props. On this unit the props are spoofed: they say locked/green while the bootloader is unlocked.

Result already read by Surface Duo Bot at 8:16 PM PST with Louis's OK (read-only getvars):

| Query | Value |
|---|---|
| unlocked / secure | yes / yes |
| current-slot | a (slots a and b both bootable and successful, retry-count 7/7) |
| get_unlock_ability | 1 |
| is-userspace | no (this is bootloader fastboot, not fastbootd) |
| max-download-size | 367521792 bytes (0x15E00000) |

So the branch is **Branch U (unlocked)**, section 4. There is NO unlock step in this runbook and the tool has no unlock command: nothing here wipes anything by unlocking.

Re-running the read-only check later [tool] (only after Louis's own yes to a fresh reboot to the bootloader; the tool never reboots the device):

1. [raw] `adb reboot bootloader`, then `fastboot devices` (exactly one line ending in `fastboot`).
2. `opos-duo bootloader-truth --allow-fastboot` (dry run: `PLAN:` lines, zero device calls), then `opos-duo bootloader-truth --allow-fastboot --execute`.

Expected summary lines: `LOCK STATE: UNLOCKED (...)`, `UNLOCK ABILITY: 1`, `CURRENT SLOT: a`, `AVB CUSTOM KEY: UNKNOWN (... never write or erase it)`, and `product: surfaceduo`. `Device critical unlocked: false` next to an unlocked device is NORMAL on this unit's bootloader version (SAFETY).
If the answer is ever `LOCKED`, `UNKNOWN`, or the sources disagree: STOP and use section 5 (fallback) or hand the output to Surface Duo Bot. Do not guess.

### 3.1 Partition facts read from this unit (sizes decide every write)

| Partition | Size |
|---|---|
| boot_a / boot_b | 96 MiB |
| dtbo | 16 MiB |
| vbmeta_a / vbmeta_b | 64 KiB |
| super | 14 GiB |
| userdata | about 223 GB |
| vbmeta_system_b | 0x3E5000 (larger than vbmeta_system_a) |
| xbl_config_b | 0x3F5000 (larger than xbl_config_a) |

The _a and _b copies of a partition are NOT always the same size. Never assume one slot's size for the other; take each size from that partition's own entry in the verified backup manifest.

## 4. Branch U (primary): the bootloader is UNLOCKED

Start with the verified backup manifest in force (Gate B), exactly one device, and the battery rules met.

U1. Slot check: [raw] `fastboot getvar current-slot`. Require `a`. If it says `b` (TWRP sessions can flip the slot by themselves; BLF, SAFETY): STOP and escalate to Louis with the exact output (Surface Duo Bot reports it). Never run or suggest `fastboot set_active` or `--set-active=...`: slot-flag changes are on the never-list and hard-blocked in the tool. Re-read `current-slot` right before EVERY RAM boot.
U2. Misc check: `opos-duo misc-check --dir <BACKUP_DIR>` must say Clean or ParkingBrake. Poisoned -> section 6 first.
U3. Size gates (new hard rules, enforced in code by `safety::check_image_fits` and the never-list):
   - Write by IMAGE SIZE only. Never raw-dd a whole partition. Any `dd of=/dev/block...` without an explicit `count=` is hard-blocked.
   - Size-check every image against its target partition BEFORE any write: image size > 0 and <= that partition's own size from the manifest; unknown partition size = refuse.
   - Never write `vbmeta_system_a/b` or `xbl_config_a/b` (nor any vbmeta, xbl*, abl*, tz, hyp, aop ...): they are on the never-list, enforced in code. The flip-side sizes above are exactly why.
   - **RAM-boot path (U4 to U7(a)): `userdata` is the ONLY partition written.** The writes are the `rootfs.img` placement (a file on userdata, U6) and the initramfs's own `e2fsck` and `resize2fs` of that userdata filesystem at first boot. The boot image is booted from RAM and is never written. Nothing in this runbook or in the tool writes vbmeta. The only other write anywhere is the separately gated, one-time 2 KiB `misc` zero (section 6.1, only if poisoned and approved).
   - **Persistent path (U7(b), A5) is separate and gated.** It writes only `boot_a` (and `dtbo_a` when shipped), by image size, and only after every gate listed in U7(b).
U4. Plan [tool, plan only: it never executes anything]: `opos-duo plan-boot --mode ram --boot-image <opos-boot.img> --image-dir <OPOS_IMAGE_DIR> --max-download-size 367521792`. Add `--pin <pin file>` (so the pinned debug-shell boot image is recognised), `--dtbo-image <dtbo.img>`, `--rootfs-image <rootfs.img>`, `--userdata-size <bytes>`, and `--ack-userdata-wipe` only when applicable. `--backup <BACKUP_DIR>` is optional for RAM mode and mandatory for persistent modes. It prints REFUSED/WARNING lines, numbered steps, and always ends with `NOT EXECUTED: this is a plan only`. A RAM-boot plan prints a WARNING that the passwordless USB root telnet shell is accepted for the RAM test boot only. Read the whole plan to Surface Duo Bot.
   Persistent modes (`--mode fastbootd` or `--mode dd`) are refused unless `--debug-shell-removed` is passed. Pass `--debug-shell-removed` only after the image sign-off confirms that the passwordless USB root telnet shell is REMOVED (not disabled). They are also refused unless `--stock-ram-boot-proven` (a RAM boot of the stock boot image came up, section 7.0 step 2) and `--restore-rehearsed` are passed (section 7.0, and then a separate yes from Louis), and the verified backup must hold boot_a, dtbo_a, boot_b and dtbo_b (hash-verified), and always refused for the debug-shell boot image (matched by its known sha256, by `--pin` with `boot_debug_shell=present`, or by a sibling `<boot image>.boot-record.txt` that says `purpose=ram-test`, `persistent_install=forbidden` or `INITRAMFS_DEBUG_SHELL=enabled-ram-test-only`); no flag overrides that. Record lines are matched ignoring case, spacing and a BOM. If there is no boot record next to the image, `plan-boot` cannot read one: it prints a WARNING and the only remaining debug-shell gates are the known hash, `--pin` and the `check-persistent-image.sh` step of U7(b), which is therefore mandatory.
   **vbmeta preflight (first thing it does):** if the OPOS image set ships any vbmeta image (any file, symlink or directory whose name contains `vbmeta`, found by scanning `--image-dir` recursively, for example the kernel package's `boot/vbmeta.img-<kernel version>-...`, or in the boot, dtbo or rootfs paths) or the build asks for a vbmeta/AVB/verity flag (`--flag`), the plan is a single line `STOP: the OPOS image needs a vbmeta change (...). This tool never writes vbmeta. Flag it to Surface Duo Bot and do nothing else.` Do exactly that: stop, send the line to Surface Duo Bot, change nothing. The first OPOS boot never touches vbmeta, and nothing in this tool or runbook writes vbmeta.
   Persistent plans also refuse: a backup without boot_a/boot_b/dtbo_a/dtbo_b with matching manifest sizes and sha256 values (no rollback possible), any image larger than its target partition's size from the manifest, a rootfs larger than userdata or without the wipe acknowledgement, and a write mode that would touch boot_b or dtbo_b.
**Required order for the RAM-boot path (all three, in this order):**
1. **Stock proof is SKIPPED for now.** No stock boot image is available. Persistent `plan-boot` modes still require `--stock-ram-boot-proven`, so this proof stays a hard requirement before any permanent install.
2. **Stage and userdata prep.** U4a and U6: verify the OPOS images, then format userdata from recovery and place the rootfs with `opos-duo stage`.
3. **OPOS RAM boot.** U7(a).
The dumps are not part of the RAM-boot path any more; they are required before any permanent install (Louis, 2026-12-08 23:10: "No, skip the copy until before a permanent install"). `opos-duo stage` does not need the dumps; it still requires `--serial <SERIAL>` to match the expected serial from the local environment variable `OPOS_DUO_EXPECTED_SERIAL` (serial pin; the value is never stored in the repo).

Dumps are read-only with an explicit count, with hashes in the manifest under `<BACKUP_DIR>`, and are required before any permanent install (`plan-boot --mode fastbootd|dd` refuses without all four, with matching size and sha256). The known dump routes are blocked today: the Duo has no root (no `su`) and its bootloader has no `fastboot fetch`; any new route needs Louis's yes first.

U4a. Verify the staged images [tool, dry run, host files only]: `opos-duo stage --pin tools/opos-duo/pins/first-ram-boot.pin --boot-image <opos-boot.img> --rootfs-image <opos-rootfs.img> --userdata-size <bytes> --ack-userdata-wipe --serial <SERIAL>`, with `OPOS_DUO_EXPECTED_SERIAL=<SERIAL>` set in the operator's local environment (not in the repo). It checks, with no device call, that `boot.img` is 34074624 bytes with the pinned sha256, that `opos-rootfs.img` is 2798649344 bytes with the pinned sha256, and that both match the boot record (`<boot image>.boot-record.txt`: `boot_img_sha256`, `boot_img_bytes`, `flashed=no`, `purpose=ram-test`, `INITRAMFS_DEBUG_SHELL=enabled-ram-test-only`, `rootfs_sha256`), and that the rootfs fits userdata. It prints the token `STAGE-<12 hex>`. The token is computed from the pinned boot and rootfs sha256 and is the same with or without `--dir <BACKUP_DIR>`; when supplied, `--dir` performs an informational dump check only. The pin file is required input; never edit it to make a check pass and never guess a hash. Any mismatch is a STOP. `boot.img` carries the passwordless USB root shell: RAM test boot only, never persistent.
U5. Recovery for userdata preparation (A4) [raw, RAM only, no flash]: only when a rootfs is being installed: `fastboot boot <recovery.img>` (a RAM-bootable recovery, never flashed). Expect recovery on the phone and `adb devices` to list it as `recovery`. STOP on `Device Error` or `Failed to load/authenticate boot image`: that is one RAM-boot failure; section 6, never retry the same image.
U6. Userdata preparation from that recovery (wipe accepted for the first RAM boot; R§0.6, PORT-GUIDE step 3): format userdata [raw, by hand in recovery; the tool never formats]. The rootfs goes on userdata as `/data/rootfs.img` because the initramfs loop-mounts it via `datapart=/dev/sda6`. Then place it with [tool]: the same `opos-duo stage ...` command as U4a plus `--execute --allow-device-writes --confirm <STAGE token>`. After checking the gates it runs once each, never retried: `adb devices` (exactly one connected device, in state `device` or `recovery`, whose serial equals `--serial`), `adb get-state` (must be `recovery`), `adb shell id -u` (must be 0), `adb shell cat /proc/mounts` (must show a block device mounted on `/data`, otherwise the push would land in the recovery ramdisk), `adb push <rootfs> /data/rootfs.img`, then `wc -c` and `sha256sum` of `/data/rootfs.img` on the device against the pin. STOP on a mismatch, "No space", or any non-zero status; the file is left in place for inspection, and any earlier `/data/rootfs.img` was overwritten by the push. The tool writes no partition, never reboots and never runs `fastboot boot`.
U7. First OPOS boot, exactly one of:
   (a0) **Window and exposure gates (all required before the RAM boot; the passwordless USB root shell is on the cable for the whole window).**
      - Boot window: a defined window of 90 minutes by default, start and end times written down before the boot. Louis is present at the device for the whole window; if Louis is not there, no boot. Stop at the end of the window and unplug.
      - While the shell is enabled the USB cable goes to ONE trusted host only, with no other network exposure: no bridging, sharing, routing or forwarding of the USB network interface and no other machine on that link. Unplug when the window ends.
      - Abort authority: Louis or Surface Duo Bot can call STOP at any time.
   (a) **RAM boot** (default, no write to any partition): `fastboot getvar current-slot` (require `a`), then `fastboot boot <opos-boot.img>`. Expected: Debian logo, then the OPOS shell in about 60 to 90 seconds; a USB network interface appears on the host. One attempt per image. The first boot installs packages and reboots into fastboot by itself (PORT-GUIDE step 5): when back in fastboot, check `current-slot`, then RAM boot the same image once more.
   **OPEN GATES before any persistent install (unresolved; each blocks U7(b) until it is closed and recorded):**
      - O1. The boot-record field names (`boot_img_sha256`, `boot_img_bytes`, `flashed`, `purpose`, `INITRAMFS_DEBUG_SHELL`, `rootfs_sha256`) are UNVERIFIED against a real record: no real record file has been checked.
      - O2. `check-persistent-image.sh` has NEVER been seen printing `verdict=allowed` on a real image, so its allowed path is untested.
   (b) **boot/dtbo-only write via fastbootd or dd** (persistent, needs A5). All of these gates come first, in order, and each is a STOP if it fails:
      1. Image sign-off states that the passwordless USB root telnet shell is REMOVED (not disabled), and the image is NOT the debug-shell `boot.img` (the tool refuses that one for every persistent plan).
      2. Check the boot image's sha256 against the pin and against its boot record (`opos-duo stage` dry run from U4a, or `sha256sum` against the pin and `boot_img_sha256` in the record).
      3. Run [raw, host, read-only] `bash packaging/opos-os/boot/check-persistent-image.sh --report <boot.img>` (from Bot 3's branch `opos/os-image-8x`). Require `debug_shell=absent` and `verdict=allowed`. The CI RAM-test image reports `debug_shell=present` and `verdict=forbidden`: that is EXPECTED for it and means there is no persistent install of that image. `debug_shell=unknown`, an inspection failure or any other output is a STOP.
      4. Open gates O1 and O2 above are closed.
      5. The restore rehearsal of section 7.0 is done: all four hash-verified stock boot_a, boot_b, dtbo_a and dtbo_b dumps are in `<BACKUP_DIR>` and a RAM boot of the stock boot image was seen to come up.
      6. Louis gives a separate yes (A5) after the rehearsal.
   Then run `opos-duo plan-boot --backup <BACKUP_DIR> --mode fastbootd --boot-image <opos-boot.img> --image-dir <OPOS_IMAGE_DIR> --max-download-size 367521792 --debug-shell-removed --stock-ram-boot-proven --restore-rehearsed`, or the equivalent command with `--mode dd`, first. The write itself is typed by the operator from the plan. The bootloader's own fastboot answers `Device Error` for boot writes on this unit (expected, not a bad image), so never `fastboot flash` from the bootloader. fastbootd: reboot to fastbootd, require `fastboot getvar is-userspace` = `yes`, then flash `boot_a` (and `dtbo_a` when shipped) by the image's exact size. dd: from a running or recovery root shell, push the image, write with `dd ... bs=4096 count=<image size / 4096>` (an explicit count, never a whole-partition dd) to `boot_a` (and `dtbo_a`), read back the same byte count and compare the sha256. Only `boot_a`/`dtbo_a`; never `boot_b`/`dtbo_b`; never vbmeta.
U8. If the boot fails or crashes: do NOT retry the same image. Section 6, then the rollback in section 7 if boot_a/dtbo_a were written.
U9. After U6 userdata holds the Droidian rootfs, so stock Android would normal-boot over a foreign rootfs and POISON `misc` (SAFETY mechanism 1). After U6 never normal-boot the slot; RAM boot only, and restore (section 7) before any normal boot.

## 5. Branch L (documented fallback only): the bootloader reads LOCKED

Not this unit today. Kept in case a later read-only check ever says `LOCK STATE: LOCKED`. While locked, RAM-booting unsigned images, `fastboot flash userdata` and every flash are impossible, so OPOS cannot first-boot. The tool has no unlock command and hard-blocks every `flashing` verb except `get_unlock_ability`.

1. STOP. Hand the output to Surface Duo Bot; do not touch the phone further.
2. Any unlock is a manual decision outside this tool: it needs Louis's own explicit yes, `UNLOCK ABILITY: 1`, a verified backup manifest that includes misc, boot and dtbo, and it erases userdata (the userdata wipe is already accepted for first boot, nothing else is). Never lock again; never cycle lock/unlock.
3. Afterwards re-run step 0 and continue with Branch U only when it says `UNLOCKED`.

## 6. Misc poison and slot wedge

### 6.1 Misc poison (BCB poison)

Cause: stock Android normal-booted over a foreign rootfs and wrote `boot-recovery --prompt_and_wipe_data` into `misc` (SAFETY mechanism 1).
Symptom: every `fastboot boot` fails with `Failed to load/authenticate boot image: Device Error` on both slots, including known-good stock/TWRP images; `fastboot continue` says `Failed to load image from partition`; getvars and slot counters look pristine; a power cycle does not clear it.
Detect: `opos-duo misc-check --dir <BACKUP_DIR>` inspects the BACKED-UP misc. The live check is part of `zero-misc` (it reads the first 2048 bytes).
Cure (documented): from a RAM-booted recovery with a root adb shell, zero the first 2 KB of misc. Needs Gate B (verified backup containing misc) and its own explicit go from Surface Duo Bot:

```text
opos-duo zero-misc --dir <BACKUP_DIR> --root-mode recovery
opos-duo zero-misc --dir <BACKUP_DIR> --root-mode recovery --execute --allow-device-writes --confirm ZERO-MISC-<12 hex>
```

The dry run makes NO device calls. It inspects only the backed-up misc, prints the planned counted `dd`, and prints the token `ZERO-MISC-<12 hex>`, where the hex value is the first 12 characters of the verified manifest sha256.

With `--execute --allow-device-writes --confirm <token>`, the tool first checks the flags and token, then reads the live first 2048 bytes. If the live misc is not poisoned, it writes nothing. Otherwise it checks `id -u` is 0, writes once with exactly `dd if=/dev/zero of=/dev/block/by-name/misc bs=2048 count=1`, re-reads, and fails with `NotZeroAfter` if misc is not clean. It never retries. A pending `bootonce-bootloader` (ParkingBrake) is not poison and is left alone.
OPEN, not resolved by research: if the poison blocks the RAM boot of the recovery itself, the documented cure cannot start. `fastboot erase misc` is reported to work from the bootloader (BLF) but is outside this tool's allowlist and was reported not to clear the slot wedge. Do not try it; report to Surface Duo Bot, who decides with Louis.

### 6.2 Per-slot RAM-boot wedge

Symptom: after a crashed RAM boot, the current slot rejects ALL RAM boots (even TWRP) with `Device Error`; `fastboot erase misc` and power cycles do not clear it; getvars pristine (SAFETY mechanism 2).
Detect: `current-slot` is X, misc is clean, `fastboot boot <known-good>` fails on X.
Recovery: none by this runbook or tool. Slot-flag changes (`fastboot set_active`, `--set-active=...`) are on the never-list: STOP and escalate to Louis with the exact output (Surface Duo Bot reports it). Do not suggest or run a slot change; there is no replacement for the removed `set_active` recovery.
A clean misc plus a failing slot, or both slots failing: STOP. This is the state the SAFETY doc says is indistinguishable from a brick. Collect `fastboot getvar all` (strip the serial), do not flash, do not lock/unlock, ask the community and Louis.

### 6.3 Crashed image rule

One RAM-boot attempt per image. A crashed image is never retried "to see if it repeats". Change one thing per boot cycle (new kernel OR new DTB, not both).

## 7. Rollback: boot and dtbo only, by image size, from the verified backup

What it restores: the current system's `boot` and `dtbo` (slot a and/or b) exactly as backed up. What it never does: write vbmeta (vbmeta_a/b stay backed up and verified; restoring them is **BLOCKED**, the never-list stands and nobody is asked to change it), vbmeta_system_*, xbl_config_*, or any partition outside boot_a, boot_b, dtbo_a, dtbo_b.

0. **Restore rehearsal (required before any persistent install, A5). A dry run alone is NOT enough.** All three parts, in order, each a STOP if it fails:
   1. **Known-good stock images on hand, hash-verified.** `<BACKUP_DIR>` must hold stock `boot_a`, `dtbo_a`, `boot_b` and `dtbo_b` images, and `opos-duo verify --dir <BACKUP_DIR>` must pass (it re-hashes every file against the manifest). Check by listing file names and sizes only. If a backup does not hold boot or dtbo dumps (an older or partial backup of about 41 MB cannot hold them), capture them first with a READ-ONLY Magisk root dd: `opos-duo backup --out <BACKUP_DIR> --execute` (adb-su, reads only, never `of=`), or by hand [raw] `adb -s <SERIAL> exec-out su -c "dd if=/dev/block/by-name/boot_a bs=4096 count=<size/4096>"` redirected to a file on the host, with the explicit count taken from `blockdev --getsize64` and the same for `dtbo_a`, `boot_b`, `dtbo_b`; hash the file on the host twice, and re-verify the manifest. `plan-boot` in persistent modes refuses a backup without these four images.
   2. **Stock RAM boot proof (no writes).** [raw] `fastboot getvar current-slot` (require `a`), then `fastboot boot <BACKUP_DIR>/<stock boot_a image>`, and observe that the stock system comes up. One attempt. This proof is currently skipped because no stock boot image is available, but remains mandatory before any permanent install: only then may the operator pass `--stock-ram-boot-proven` to persistent `plan-boot`. The userdata wipe removes Android and Magisk, which is why the required dumps need a new read-only route before a permanent install, not a reason to block the RAM test. After U6 userdata holds the Droidian rootfs, so booting stock Android over it can poison `misc` (U9). Check misc (section 6.1) afterwards.
   3. **Restore dry run and reachability.** Run the restore dry run for `boot_a,dtbo_a` in the mode that would be used (step 3 below), read the whole output to Surface Duo Bot, confirm that mode's route is reachable without any write (`fastboot getvar is-userspace` = `yes` in fastbootd mode, or a root shell on the device for dd mode) and that the token matches the manifest. No restore is executed during the rehearsal.
   Only after all three may the operator pass `--restore-rehearsed`, and only after that does Surface Duo Bot ask Louis for the separate yes.
1. Gate: the same verified backup manifest (`opos-duo verify --dir <BACKUP_DIR>` passes). The tool re-hashes every file it is about to write against the manifest and refuses if one changed.
2. Size rules: the file's size must equal the manifest size for that exact partition name (a and b are separate entries); dd mode also needs a multiple of 4096 bytes, written with `bs=4096 count=<size/4096>`. Never a whole-partition raw dd.
3. Dry run [tool]: `opos-duo restore --dir <BACKUP_DIR> --targets boot_a,dtbo_a --mode fastbootd`. For dd mode, use `opos-duo restore --dir <BACKUP_DIR> --targets boot_a,dtbo_a --mode dd --su` when required. The dry run makes zero device calls. Per target, it prints the size, the 4096-byte block count, and the exact commands. It also prints `restores boot and dtbo only, by image size`, `vbmeta is never written`, and the token `RESTORE-<targets sorted, joined with +>-<12 hex>`.
4. Execute [tool] (needs its own go from Surface Duo Bot): add `--execute --allow-device-writes --confirm <token>` and, for fastbootd, `--allow-fastboot`.
   - fastbootd: the preflight requires `is-userspace: yes` and `battery-level` of at least 30. Otherwise the tool refuses. Bootloader fastboot gives Device Error. Runs `fastboot flash <target> <file>` once per target. There is no read-back in fastbootd: check by booting, or re-read in dd mode.
   - dd (from a running or RAM-booted root shell): per target, the tool pushes the image, checks the sha256 of the pushed file on the device (mismatch = no write), runs the counted `dd` write, then performs a counted read-back sha256. A read-back mismatch is a loud failure and nothing further is written.
5. Stops at the first failure and never retries.
6. After a rollback, check misc (section 6.1) before the first normal boot. A rollback does not restore userdata; personal files come from the Phase 1 backup folder.
7. vbmeta rollback is not available. If a situation seems to need it, STOP and report to Surface Duo Bot with the exact output.

## 8. Evidence to hand back

Per step: the exact command, the exit status, the output lines with serial removed, the fact that the verified backup manifest was in force, and the time (America/Los_Angeles). Do not paste images or identifiers into chat or git.

## 9. Tool reference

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

Every [tool] command in this runbook uses exactly these subcommands and flags.
