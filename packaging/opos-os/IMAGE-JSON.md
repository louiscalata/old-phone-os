# Image manifest formats

**DEFAULT decision:** reserve format 1 for the community-base layout and format 2
for the minimal mmdebstrap layout at `/etc/opos/image.json`. Louis can overrule
this decision; the owner question remains open.

| | Community-base image | Minimal mmdebstrap image |
|---|---|---|
| `format` | Integer `1` | Integer `2` |
| Keys | `format`, `version`, `revision`, `build_id` (first 12 revision characters), `source_date_epoch`, `base` (`sha256`, `os_release`), `home_url`, `switches`, `files` (array) | `format`, `build_id`, `version`, `revision`, `source_date_epoch`, `repository_url` |
| Writer | Community-base builder under `packaging/duo-os/` | `packaging/opos-os/build/mmdebstrap-customize.sh` |
| Reader | `src/opos/image_identity.py` (`parse_manifest`) | `packaging/opos-os/build/verify-rootfs.sh` |

A reader must refuse any format it does not know. The community-base reader
continues to reject format 2 with `unsupported image manifest`. The minimal
image verifier requires integer `2` exactly: `1`, `true`, and `2.0` are refused
with `format must be integer 2`. Format 2 changes only the format number; its
other keys stay unchanged. Format 1 and its reader remain unchanged.
