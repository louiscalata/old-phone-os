# OPOS v1 mockup frame specification

Use [DESIGN.md](DESIGN.md) for Ledger tokens and [DESIGN-BRIEF.md](DESIGN-BRIEF.md) for product behavior. The standalone HTML uses one CSS pixel per dp. The assumed Duo device scale is 2.5 physical pixels per dp. The example values, including model labels, computer timings, countdowns and version, illustrate states rather than measurements of this UI. “Nemotron 3.5 Bolt” is an illustrative computer model label. “On-device model” is the generic title for the example Duo lane, which is Off throughout these Ask and saved-question examples.

## Canvas and shared geometry

All bounds below are `(x, y, width, height)` in panel-local dp. Add 573.6 to x on the right panel in a dual frame.

| Layout | Canvas | Panel and hinge regions |
| --- | --- | --- |
| Dual portrait | 1113.6 × 720 | Left `(0, 0, 540, 720)`, empty hinge track `(540, 0, 33.6, 720)`, right `(573.6, 0, 540, 720)` |
| Single portrait | 540 × 720 | Active panel `(0, 0, 540, 720)` |

Clip paint, strokes, focus and controls to their own panel. The empty hinge track exposes the background outside the UI. Keep every control at least 48 × 48. Use the four supplied embedded faces and the Ledger colors. Each fragment link isolates one canvas through `:target`. The default gallery includes both single Notes views. Every canvas carries the 13 dp label “Mockup with example values — not a screenshot of the running app” in a dedicated upper slot below the masthead.

| Shared slot | Bounds and content |
| --- | --- |
| Masthead | `(16, 16, 404, 48)`, “OPOS GPU Link” on dual left or single. Settings has its own masthead. |
| Settings or Close | `(428, 16, 96, 48)` on dual right or single. Settings stays visible and disabled during pairing. |
| Link status | `(16, 68, 508, 24)` on dual left or single. Name Example computer in the status. |
| Mockup label | `(16, 96, 508, 24)` on dual left or single. |
| Bottom tabs | `(16, 656, 508, 48)` on dual right or single. Ask, Notes and Info are three equal targets with 8 dp gaps. Selection uses an Ink border, underline and Selection fill. Hide the tabs while typing. |
| Composer | Input `(16, 596, 416, 52)`, Send `(440, 596, 84, 52)` on dual right or single. “Ask the models…” is the placeholder. |

Use “Example computer · USB-C connected” for the linked state. The waiting and cable-out exceptions are listed below. Completed computer cards show the source at the top, then the model name with Done, example time and word count, and the answer as the largest text in the card. Off Duo cards show only the source, model title and Off: no Done, timing, word count or answer. Answer cards have no separate scrollbar. Use the computer-first order for live, saved and Info sources and the Rewrite choices.

## 01 — Dual Ask with answers

Dual flat, linked. The on-device model is Off, matching Settings, Info and Q7’s default deferred by the owner. The computer lane answers.

| Panel | Regions |
| --- | --- |
| Left | Masthead and linked status. A 48 dp high History button linking to frame 08, with “3 saved questions” alongside it at `(16, 140, 508, 48)`. Three dated, tappable rows at `(16, 200, 508, 312)` as a group. |
| Right | Settings. Question at `(16, 84, 508, 84)`. Computer and Duo cards at `(16, 180, 248, 152)` and `(276, 180, 248, 152)`. Composer with Send, then tabs with Ask selected. |

“What is 48 divided by 6? Reply with just the number.” returns “8” from the computer; its retained illustrative metric is “0.6 s · 1 word”. The Duo card shows Off without a result or timing. The three History rows open the corresponding saved questions in frame 08.

## 02 — Dual first-plug pairing

Dual book, new pairing request pending. On the left show the masthead, “Example computer · USB-C waiting for approval”, and three steps. Open GPU Link Companion on Example computer, compare both codes, and choose Allow only if the codes match. Put the steps at `(16, 200, 508, 312)` as a group. On the right show disabled Settings and the following dialog.

| Region | Bounds and content |
| --- | --- |
| Dialog | `(16, 144, 508, 440)` with 24 dp inset and 12 dp gaps. “Pair with Example computer?” |
| Instruction and code | “Check that the same code is on the computer.” comes above “Pairing code”, “738 414” and “45 s left”. Use 56 sp and speak “7 3 8, 4 1 4”. |
| Disclosure | “If the codes differ, choose Not now.” followed by “If you allow pairing, this computer can see the questions you send to its models and any notes you send to it for rewriting. It may also keep copies of model files.” |
| Actions | Equal outlined “Allow” and “Not now” in one 48 dp high row after the disclosure, with a 12 dp gap. Approval always requires explicit Allow. |

## 03 — Single portrait Ask

Single right, linked, with the on-device model Off. Use the same question, completed computer card and Off Duo card as 01. Put the question at `(16, 132, 508, 84)` and the two cards at `(16, 224, 508, 132)` and `(16, 368, 508, 132)`. At `(16, 512, 232, 48)`, “History · 3 saved questions” opens the saved example. Show the composer and Send above the bottom tabs with Ask selected.

## 04 — Single first-plug pairing

Single left, new pairing request pending. Show the masthead, disabled Settings, the same named waiting status and the same dialog bounds, 56 sp code, disclosure and actions as 02. Use “Open the companion. Compare codes. Allow only if they match.” as the short step line above the code. The prompt owns the interaction area.

## 05 — Dual Settings

Dual flat. Both panels use Paper. On the left show “Surface Duo”, the linked status, and a device facts card at `(16, 148, 508, 296)` with “History storage” (3 entries · 12 KB), “Paired computer” (Example computer) and “On-device model” (Off). The right panel has Settings and Close at the top. Put values and a chevron at the right of navigation rows.

| Right row | Bounds | Example |
| --- | --- | --- |
| Wi-Fi | `(16, 84, 508, 56)` | Connected |
| Brightness | `(16, 148, 508, 56)` | 60% |
| Battery | `(16, 212, 508, 56)` | 72% · Charging |
| Stay awake | `(16, 276, 508, 56)` | During an ask |
| About | `(16, 340, 508, 56)` | Version 0.1.0 |
| History (Clear history required for v1) | `(16, 404, 508, 88)` | 3 entries · 12 KB and a “Clear history” button |
| On-device model | `(16, 504, 508, 56)` | Off, switch |

At `#f5-model` the On-device model row has an Ink outline and receives focus when reached from Info. At `#f5b` the right panel shows the confirmation card `(16, 212, 508, 300)`. Use “Clear history?” and “Delete saved questions and answers from this Duo?” Put Cancel and Clear in the bottom row. This depicts the required v1 history-only control, deleting saved questions and answers only; it does not implement Q6’s proposed, deferred “Clear history and notes” default. Q6’s expanded deletion scope (“Clear history and notes”, including Notes and saved rewrites), API/D-Bus adapter and storage guarantees remain proposed. Settings v1 (#332) merged on 2026-12-08 per the owner’s check but lacks this control and the on-device model switch.

## 06 — Dual Notes with an open note

Dual book, linked. The left panel shows “Field notes”, its count, and “Cable checklist” and “Panel notes” in the list beginning at y=200. The selected note has a distinct border, fill and underlined text. A dedicated “New note” button sits at `(16, 588, 152, 48)`.

The right panel shows the note name in the editable Title field. In order, place the Title label at `(16, 92, 508, 24)`, Title field at `(16, 116, 508, 48)`, Body label at `(16, 176, 508, 24)`, and Body field at `(16, 200, 508, 348)`. The example body reads “Use a USB-C data cable. Open GPU Link Companion on the computer. Compare the pairing code.” At `(16, 588, 508, 48)`, place save status, Rewrite note and Save in one row. Start at Saved with Save disabled. Editing Title or Body enables Save and shows Unsaved changes. Reverting or saving restores the Saved state. Notes is selected in the bottom tabs.

## 07 — Dual Rewrite with computer selected

Dual book, linked, Shorten to bullets selected. The left panel shows “Notes › Rewrite” at `(16, 148, 508, 40)` and Before with the note name at `(16, 200, 508, 148)`. At y=372, label the computer-first choices “Run on”. Put “Your source text will be sent to the paired computer.” directly beneath “On the computer” in its column. After a 24 dp gap below Run on, at y=516, label “Tidy prose” and “Shorten to bullets” as “Style”. Provide a check, underline, Ink boundary and Selection fill on both selected buttons.

The right panel shows After at `(16, 148, 508, 248)`. At `#f7`, it shows “On the computer”, “Nemotron 3.5 Bolt” with Done, “Not measured · 16 words”, and the three rewritten bullets. Discard and Accept share the row at y=588. At `#f7b`, After reads “Run the rewrite to see the preview.” and Cancel and Run occupy the same row. Notes is selected in the bottom tabs.

## 08 — Dual History with the cable out

Dual flat, read-only saved questions. The left shows “Example computer · USB-C cable out” in Error and the three History rows from 01. The active row is selected. The right shows “Saved question”, its date and text at `(16, 136, 508, 84)`, then computer and Duo cards at `(16, 232, 508, 132)` and `(16, 376, 508, 132)`. The computer answers and illustrative saved times remain visible. All three saved entries record the Duo lane as Off, without Done, timing, word count or answer.

At y=568 show disabled Refresh on Paper with a dashed outline and Label text, alongside “Reconnect the USB-C cable to refresh this question.” The Ask tab stays selected. `#f8`, `#f8b` and `#f8c` show the three saved entries.

## 09 — Single Notes list and editor

Folded-back, verified active right panel, linked. In `#f9` or `#f9a`, use the note list and standalone New note from 06. Opening “Cable checklist” takes the viewer to `#f9b` and its editor. Place the Title label at `(16, 140, 508, 24)`, Title field at `(16, 164, 508, 48)`, Body label at `(16, 224, 508, 24)`, and Body field at `(16, 248, 508, 300)`, in that order. Put “← Notes”, save status, Rewrite note and Save in one row at `(16, 588, 508, 48)`. Apply the same Save state rules as 06. The Notes tab at the bottom is selected in both views. Each view has its own 540 × 720 canvas.

## 10 — Dual Ask with the keyboard open

Dual flat, linked. Keep the History entry and count on the left and place the illustrated keyboard below them at `(12, 448, 516, 256)`, extending the original box upward by 52 dp. Use five 48 dp rows with 4 dp gaps: QWERTYUIOP; ASDFGHJKL; Shift, ZXCVBNM, Delete (backspace); comma, period, question mark; Space and Return. Center each row. Ordinary keys are 48 × 48; Shift and Delete use symbols with accessible labels. Space is 248 × 48 and Return is 96 × 48. Keys cannot shrink. Keep every key within the keyboard box and left panel. Preserve the question, completed computer card and Off Duo card from 01 on the right; the Duo card has no Done, timing or answer. The focused composer at `(16, 596, 416, 52)` contains “How many minutes are in three hours?” and Send sits beside it. Hide the tab bar while typing. This is an illustrated keyboard, not a functioning input method.

## 11 — Single Info and saved pairing

Single portrait, linked. Show the named link status, Info, “Paired computer”, “Example computer” and “Pairing saved on this Duo”. The identity card is at `(16, 200, 508, 100)`. The two source cards are at `(16, 360, 248, 120)` and `(276, 360, 248, 120)`. Show the computer first with “Available” as a positive status. In the Duo card, make the On-device model and Off row one 48 dp high link to `#f5-model`.

At `(16, 568, 192, 48)`, “Forget this computer” opens the first confirmation. Info is selected in the bottom tabs. When confirmation opens, the active panel replaces the Info details with a dialog at `(16, 208, 508, 240)`.

| State | Visible wording | Actions |
| --- | --- | --- |
| `#f11b` | “Remove saved pairing?” and “Removing the saved pairing may pause an answer in progress from Example computer.” | Cancel, Review removal |
| `#f11c` | “Forget Example computer?” and “This removes the saved pairing. An answer in progress from this computer may pause. To pair again, compare a new code and tap Allow if it matches.” | Cancel, Forget |

The supplied design brief requires both confirmations and the `forget_pc_*` resources document the two Android steps. The identity recheck and optional valid fingerprint are product behavior specified in the brief. The mockup depicts a saved pairing identified by its example name.
