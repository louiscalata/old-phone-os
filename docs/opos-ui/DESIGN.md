# OPOS v1 design tokens

Use Ledger for GPU Link and Settings on Surface Duo gen 1. Both use the same fixed dark theme. Light is open for a later release.

Ledger sources are from `opos-gpu-link/android/app/src/main/` (`751eb7d`, revision association unverified). The palette and radius come from `java/os/opos/launcher/DesignTokens.java` (`OPTION_C`). Spacing comes from `res/values/spacing.xml`. Typography comes from the Java classes named below.

## Color

| Token | Value | Role |
| --- | --- | --- |
| Paper | `#0F1512` | Panel background |
| Surface | `#17201B` | Cards and inputs |
| Raised | `#1F2A24` | Dialogs and inset groups |
| Ink | `#F2F1EC` | Primary text, action fill, focus outline |
| Label | `#A9B3AC` | Secondary text, hints and metadata |
| Stroke | `#6C7A71` | Frames and control outlines |
| Hairline | `#2A3630` | Decorative dividers |
| Ok | `#4FD08A` | Positive status text and done marks only |
| Error | `#FF6B63` | Failure text and error icons |
| Selection fill | `#26322B` | Selected row, tab and text highlight |
| Selection text | `#F2F1EC` | Selected text and control labels |

Use Paper for text on an Ink-filled primary button. Use Label for disabled labels at full opacity on Paper. Use a dashed Stroke outline for disabled buttons. Pair color with a text state or an accessible name. Use a visible Ink focus outline, and keep focus visible when the keyboard opens. Use text or an icon as well as fill to identify selection.

### Text contrast

Ratios use sRGB relative luminance, rounded to two decimals. The table lists all permitted text and background pairs. A dash marks a pairing to omit. Ok and Error keep their status roles on every base.

| Text | Paper | Surface | Raised | Selection fill | Ink action fill |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ink | 16.34:1 | 14.75:1 | 13.12:1 | 11.80:1 | — |
| Label | 8.56:1 | 7.73:1 | 6.88:1 | 6.18:1 | — |
| Ok | 9.44:1 | 8.52:1 | 7.58:1 | 6.81:1 | — |
| Error | 6.63:1 | 5.99:1 | 5.33:1 | 4.79:1 | — |
| Selection text | — | — | — | 11.80:1 | — |
| Paper | — | — | — | — | 16.34:1 |

Keep all text at or above 4.5:1, including hints, disabled labels and focused or selected text. Stroke and Hairline are graphics only. Use decorative dividers where grouping is already apparent.

### Non-text contrast

| Stroke on | Contrast |
| --- | ---: |
| Paper | 4.10:1 |
| Surface | 3.70:1 |
| Raised | 3.29:1 |
| Selection fill | 2.96:1 |

On Selection fill, identify controls with an Ink outline or a distinct high-contrast fill. The Stroke outline alone falls below 3:1 on this background.

## Shape, spacing and input

| Role | Value | Source |
| --- | --- | --- |
| Card and sheet radius | 16 dp | `DesignTokens.OPTION_C.radiusDp` |
| Card stroke | 0.5 dp | `spacing.xml`, `card_stroke` |
| Spacing | 4, 8, 12, 16, 24 dp | `spacing.xml`, `space_xs` through `space_xl` |
| Minimum hit region | 48 × 48 dp | OPOS requirement. `PairingPrompt.java` cites 48 dp for its smaller inner action. |

Use 16 dp panel insets, 12 dp between cards, and 8 dp between related controls. Clip paint, strokes, shadows, focus, touch and the keyboard to their panel regions. Keep the hinge clear. At the assumed 2.5 px/dp scale, 48 dp is 120 physical px. Verify touch targets on the target image.

## Type

Use Inter Regular (400) for reading, Inter Medium (500) for labels and actions, Inter Semibold (600) for titles and emphasis, and JetBrains Mono Medium (500) for metrics and compare codes. `Typography.java` maps the Ledger faces, uses −0.01 em for display tracking, and turns on `tnum` for state numerals. Use tabular figures for times, counts, percentages and codes. Group six-digit codes as `XXX XXX` and speak the digits in two groups.

Make the answer the largest text within its card. Put the source label first, followed by the model title and secondary timing and word count. Use the main display role for short answers. For longer answers, wrap the text and let the reading region scroll as a whole while preserving the answer hierarchy. At baseline text scale, use the following sizes in logical units. Scale text with the user's text preference and allow wrapping, scrolling or a stacked layout.

| Role | Size | Tracking | Line height | Size source |
| --- | ---: | ---: | ---: | --- |
| Section title and card title | 16 | −0.01 em | 1.2 | Jaryo `fs-4` and `typography.title` |
| Main title, question and short answer | 24 | −0.01 em | 1.2 | Jaryo `fs-6` with Ledger display tracking |
| Body and actions | 14 | 0 em | 1.5 | Jaryo `fs-3` and `typography.body` |
| Metadata and metrics | 13 | 0 em | 1.35 | Jaryo `fs-2` and `typography.meta` line height. OPOS keeps tracking neutral for mixed-case source labels. |
| Pairing code, dual or single | 56 sp | 0 em | 1.0 | `PairingPrompt.java`, `CODE_SP_INNER` |

Jaryo fallbacks come from `jaryo.tokens.json`. The staged Ledger `Typography.java` delegates heading, subheading and body sizes to `TypeChoice`. Its numeric role configuration is missing from this snapshot. `PairingSheetModel.java` separately specifies 48 sp inner and 34 sp cover for its sheet fit calculation. OPOS uses the live modal’s 56 sp compare code on either Duo panel layout. The Android cover’s 36 sp role is sized for its compact cover prompt.

## Settings token replacements

Use these values in place of the placeholders in `old-phone-os/rust/crates/opos-settings/src/tokens.rs` (old-phone-os PR 332, head `0e79c75`, revision association unverified). Per the owner’s GitHub check, #332 merged as `af94cd1` on 2026-12-08.

| Field | Replacement |
| --- | --- |
| `TYPE` | Inter Regular / Medium / Semibold and JetBrains Mono Medium for metrics, using the roles above |
| `FRAME` | `#6C7A71`, 0.5 dp on cards |
| `MODULAR_SCALE_RATIO` | Keep `None`. Use explicit role sizes 13, 14, 16, 24 and a 56 sp pairing code. |
| `THEMES` | One public value, `Dark` |

## Do not

- Draw through the hinge or use it for input, focus or gesture targets.
- Encode state with color alone or use Ok for primary actions.
- Shrink labels or hit regions to fit a split layout.
- Add shadows, gradients, decorative copy or motion to mark state changes.
