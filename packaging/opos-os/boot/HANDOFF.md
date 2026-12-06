# OPOS OS Image Handoff for Surface Duo

## Artifacts
- `packaging/opos-os/boot/boot.img`
- `packaging/opos-os/rootfs/opos-rootfs.img`

Route A accepts a pinned local prebuilt boot image. Routes B and C are unavailable pending verified local build inputs.

### Integrity
Verify SHA-256 before use:
```
sha256sum packaging/opos-os/boot/boot.img
sha256sum packaging/opos-os/rootfs/opos-rootfs.img
```
Compare against the build manifest / release notes for this image. Mismatch = do not boot.
After any interrupted run, verify the boot image against its published checksum.

Boot size constraint: boot_a and boot_b are each 96 MiB (100663296 bytes). The boot.img file must be <= 100663296 bytes — fail otherwise and print the exact byte size.

## First boot and recovery

First boot is a host-assisted RAM boot. Surface Duo Bot coordinates the window. Stop at the first failed gate. If backup verification needs a new boot, stop and have Surface Duo Bot resolve that prerequisite with the owner before any recovery boot.
Verify backups including Microsoft’s recovery image, then obtain the owner’s
explicit approval for the specific window and for the destructive userdata write.
Independently verify the rootfs identity and its match to the pinned boot files.
Keep boot slots untouched during this increment. Persistent writes require a
rehearsed restore and separate approval. The ADR’s fastbootd and running Linux
alternatives apply to that later, separately gated operation.

The recovery plan must cover accidental stock Android boot over OPOS userdata,
bootloader control block (BCB) recovery, and a wedged slot. Verify the observed
active slot immediately before every RAM boot. Any temporary slot selection or
BCB change must be explicit in the authorized recovery plan. Return physically
to Boot Select and never use ordinary reboot or systemctl reboot from RAM-booted OPOS.

## First-boot layout
- `rootfs.img` goes at `/userdata/rootfs.img`.
- The integration image uses volatile state. Persistent history and on-device model placement remain pending under ADR §7.
