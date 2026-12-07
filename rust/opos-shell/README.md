<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# opos-shell
This crate plans OPOS kiosk layouts, parses and loads configuration, and prints layout plans.
It turns a hinge posture into rectangles for a Surface Duo class output
(2784x1800, 84 px hinge) and renders that plan as text.
## The two apps
- **GPU Link** uses both panels in Spanned and Unknown, one panel in other open
  postures, and no panel when Closed. The hinge stays dark.
- **Settings** is reached through a hotspot in the top-right corner of the GPU
  Link surface (96 px by default, clamped to 24..=256 px); closed postures have
  no hotspot.
## Posture thresholds
`CLOSED_BELOW_DEG`, `SPANNED_MAX_DEG` and `TENT_MAX_DEG` are provisional pending
the host-fixtures posture spec.
Hinge classification leaves `single-left` and `single-right` to explicit `--posture` selection in the CLI.
Hinge classification ignores the active half in the tent band, and the tent layout always uses the left panel.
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
