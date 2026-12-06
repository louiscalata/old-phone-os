# OPOS OS Image Handoff for Surface Duo

## Artifacts
- `boot.img`, `boot.img.sha256` and `boot.img.boot-record.txt` in an output directory outside the repository, such as `$HOME/opos-artifacts/boot`.
- `opos-rootfs.img`, `packages.manifest` and `SHA256SUMS` in the output directory passed to `packaging/opos-os/build/build-rootfs.sh`. Use a directory outside the repository, such as `$HOME/opos-artifacts/rootfs`.

Route A accepts a pinned local prebuilt boot image. Routes B and C are unavailable pending verified local build inputs.

### Integrity
From the repository root, verify the boot and rootfs artifacts before use and after any interrupted run. Set the boot and rootfs paths below to the output directories used for this build.

```sh
(
    cd "$HOME/opos-artifacts/boot" &&
    boot_checksum=$(sha256sum boot.img) &&
    boot_bytes=$(wc -c < boot.img | tr -d '[:space:]') &&
    [ "$(cat boot.img.sha256)" = "$boot_checksum" ] &&
    grep -Fxq 'boot_img=boot.img' boot.img.boot-record.txt &&
    grep -Fxq "boot_img_sha256=${boot_checksum%% *}" boot.img.boot-record.txt &&
    grep -Fxq "boot_img_bytes=$boot_bytes" boot.img.boot-record.txt &&
    grep -Fxq 'flashed=no' boot.img.boot-record.txt &&
    printf '%s\n' "$boot_checksum"
) &&
(
    cd "$HOME/opos-artifacts/rootfs" &&
    rootfs_checksums=$(sha256sum opos-rootfs.img packages.manifest) &&
    printf '%s\n' "$rootfs_checksums" | cmp SHA256SUMS -
)
```

Compare the image checksums against the build manifest / release notes. If a check fails or a checksum differs, stop before booting.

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
