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
