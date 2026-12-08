<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# opos-shell
This crate plans OPOS kiosk layouts, parses and loads configuration, and prints layout plans.
It turns a hinge posture into rectangles for a Surface Duo class output
(2784x1800, 84 px hinge) and renders that plan as text.
## Kiosk run mode
`opos-shell kiosk` draws the kiosk; `run` is an alias, and with no arguments
`opos-shell` defaults to this same mode. It creates two layer-shell surfaces
(`zwlr_layer_shell_v1`, layer bottom), one per panel, so it needs phoc or
another wlroots compositor.

- The left panel shows a GPU Link placeholder card.
- The right panel shows the Settings entry at the top-right hotspot. A tap or
  click there starts `settings_cmd` (default
  `/usr/libexec/opos/opos-settings`); only one instance runs at a time.

`--config PATH` loads the configuration from a file; a file that cannot be
loaded exits 2. Without a compositor the kiosk exits 1 with a
`cannot connect to Wayland display` message. It exits 0 when the compositor
goes away or closes a panel. Other extra arguments to `kiosk` or `run` are
usage errors (exit 2).

The client uses std only and speaks the raw Wayland wire protocol. Pixel
buffers are shared through `wl_shm` using an unlinked file in
`XDG_RUNTIME_DIR`. There is one small `unsafe` `sendmsg` call in
`src/wayland/fdpass.rs`, because stable std cannot pass file descriptors.

The current boot image lane branch `opos/os-image-8x` starts
`/usr/lib/opos/bin/opos-kiosk run` through
`phoc -E "/usr/lib/opos/bin/opos-kiosk run"`. Older image branches
(`opos/os-image-boot`, #338) start it with no arguments. Both `run` and no
arguments enter kiosk mode, and `kiosk` is an alias.

Headless phoc evidence: see the PR description.

## The two apps
- **GPU Link** uses both panels in Spanned and Unknown, one panel in other open
  postures, and no panel when Closed. The hinge stays dark.
- **Settings** is reached through a hotspot in the top-right corner of the GPU
  Link surface (96 px by default, clamped to 24..=256 px); closed postures have
  no hotspot.
## Spec-01 posture
Sensor classification uses finite f64 angles in [0,360] and known hall flags.
Both halls asserted, missing readings, future readings, or readings older than
500 ms produce unknown. The closed hall requires angle <15; the folded hall
requires angle >=195. These hall rules take priority over memory.
With both halls false, the bands are peek [0,60), book [60,175),
flat [175,200), and tent [200,360]. Previous peek, book and flat hold in
[5,65), [55,180) and [170,205), respectively; tent holds in [195,360].
Unknown clears tracker memory; reset also clears memory.

### Provisional layout mapping — pending Louis
| Spec posture | Layout posture |
| --- | --- |
| closed | Closed |
| peek | Spanned (provisional; spec 02 says "peek layout not specified") |
| book | Spanned (provisional) |
| flat | Spanned |
| tent | Tent |
| folded-back | FoldedBackRight when Right is active, otherwise FoldedBackLeft |
| unknown | Unknown |

The mapping is provisional, not an approved layout decision.
Single-left and single-right remain explicit CLI selections. Tent uses the left
panel. Existing `plan --posture NAME` names and output are unchanged.

Licence: GPL-3.0-or-later (DEFAULT, pending Louis).
## Build and test
```sh
cd rust/opos-shell
cargo test
```
`cargo run -- plan` prints the spanned layout; `cargo run -- plan --posture closed` prints the closed one.
## Compositor backend
phoc is the v1 compositor. The `smithay` configuration value maps to
`config::Backend::Smithay`, which the ADR defers until after v1.
The layout code does not care which one is used.

## Settings launch decision
`cargo run -- settings-launch --x 2783 --y 0 [--posture NAME]` reports
`settings_launch=/usr/libexec/opos/opos-settings` for a hotspot hit, or
`settings_launch=none` for a miss or closed posture. Omit the optional posture
for Spanned. Coordinates are signed 32-bit integers in output pixels; invalid
numbers or usage exit 2. This command only reports the decision and never
executes Settings. The library's `layout::settings_launch` returns the supplied
configuration's Settings argv.

## Image wiring (coordination with the boot image lane)
The image's `opos-session` (`packaging/opos-os/overlay/usr/lib/opos/bin/opos-session` on branch `opos/os-image-boot`) launches `/usr/lib/opos/bin/opos-kiosk` through phoc
when executable, otherwise `/usr/lib/opos/bin/opos-placeholder kiosk`.
The real kiosk binary from this crate must therefore be installed as
`/usr/lib/opos/bin/opos-kiosk`; its installed name differs from `opos-shell`.

The image uses `opos-link.service` and user `opos-link` (see
`packaging/opos-os/overlay/usr/lib/systemd/system/opos-link.service` on branch `opos/os-image-boot` and
`packaging/opos-os/overlay/usr/lib/sysusers.d/opos.conf` on branch `opos/os-image-boot`). GPU Link daemon packaging
uses `opos-linkd` (`native/gpu-link/packaging/opos-linkd.service` on branch `opos/gpu-link-native-rust`). The link service name must
match `opos-linkd`; the boot image lane must make that rename. It is not done here.

Headless phoc 0.46 run (pixman, 2784x1800): drawn and Settings tap verified by the coordinator; on-device run: NOT_RUN.
