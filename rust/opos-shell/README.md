<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# opos-shell
Pure layout logic for the OPOS kiosk shell: no Wayland, no threads, no I/O.
It turns a hinge posture into rectangles for a Surface Duo class output
(2784x1800, 84 px hinge) and renders that plan as text.
## The two apps
- **GPU Link** draws the main surface: the whole output when spanned, one panel
  otherwise, and nothing at all when closed.
- **Settings** is reached through a hotspot in the top-right corner of the GPU
  Link surface (96 px by default, clamped to 24..=256 px); closed postures have
  no hotspot.
## Posture thresholds
`CLOSED_BELOW_DEG`, `SPANNED_MAX_DEG` and `TENT_MAX_DEG` are provisional: they
come from a handful of measurements on one device and will be revisited once
more hardware reports usable hinge angles.
## Build and test
```sh
cd rust/opos-shell
cargo test
```
`cargo run -- plan` prints the spanned layout; `cargo run -- plan --posture closed` prints the closed one.
## Compositor backend
The backend is swappable behind `config::Backend`: phoc today, smithay later.
The layout code does not care which one is used.
