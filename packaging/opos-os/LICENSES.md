# OPOS OS Image — License Obligations

| Component | License | Notes |
|---|---|---|
| Linux 4.14 vendor kernel | GPL-2.0 | Source offer = pinned commit + patches. KERNEL_REPO=https://github.com/microsoft/surface-duo-oss-kernel.msm-4.14, KERNEL_BRANCH=surfaceduo/11/2022.902.48, KERNEL_COMMIT=ea2a9d14b73c1122c6c2d82fb39f0f11a293d9bf |
| Port kernel packaging/patches | GPL-2.0 | PORT_REPO=https://github.com/alghiffaryfa19/surfaceduo-droidian, PORT_COMMIT=a8d3a01dd2fa4e4c2929e76a45c5904e99c1b948 |
| Port scripts/adaptation | MIT | Attribution required |
| AOSP mkbootimg | Apache-2.0 | NOTICE preserved |
| common_fragments | record license as found | FRAGMENTS_REPO=https://github.com/droidian-devices/common_fragments, FRAGMENTS_BRANCH=4.14-android, FRAGMENTS_COMMIT=438e885f38dba4840677b5b4f8bf5166e21e2b32 |
| Debian/Droidian binary packages | per-package | Copyright files under /usr/share/doc in the image; build keeps them; source = snapshot/apt source |
| phoc + wlroots | GPL-3.0 / MIT | OPOS ships Droidian's phoc unmodified. If a patched phoc from the port or item repo is ever used, its GPL-3.0 source must be published with the image |
| phosh patches | GPL-3.0 | NOT used, phosh is excluded |
| libhybris | Apache-2.0 | |
| Vendor HALs/firmware | N/A | Stay on phone's own vendor partition, not redistributed |
| Flick | no license | Not used, not copied, read-only reference only |
| OPOS own code | GPL-3.0-or-later | Repo louiscalata/old-phone-os, branch opos/os-image-v1 |

Build inputs:
- BUILD_IMAGE=quay.io/droidian/build-essential@sha256:887ff647029536e2b6d68a5008ce6b5ab38e45721632ca78b1a7ffec0e1a9eeb
- KERNEL_PATCHES=0001-dwc3-msm-force-suspend-when-not-in-lpm.patch 0002-adsprpc-ratelimit-bad-ioctl-log.patch 0004-ext4-remove-android-umount_end-hook.patch 0006-sde-idle-power-collapse-off.patch

Flick (github.com/ruapotato/Flick) has no license: never fetch or copy it.
