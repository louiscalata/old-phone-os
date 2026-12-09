# Changes from v0

Written by Codex (GPT-6). v1 uses Ledger from the supplied `opos-gpu-link/android/app/src/main/java/os/opos/launcher/{DesignTokens,Typography}.java` and `opos-gpu-link/android/app/src/main/res/values/spacing.xml` (`751eb7d`, revision association unverified). It follows the 8:20 PM scope change and the accepted minimum OS ADR, with proposed amendment details labeled where used.

## Review disposition

The numbers follow the 19-item fix list in the v0 Codex Sol review dated 2026-12-05.

1. **Done.** The dual layout puts Settings and the complete pairing prompt on the right, with one composer and one full card per lane.
2. **Not done.** The legacy pairing SVG was outside this document job. Frames 02 and 04 give replacement specifications for the drawing job.
3. **Not done.** The legacy Settings SVG was outside this document job. Frame 05 gives the replacement specification.
4. **Not done.** The legacy SVGs were outside this job. The replacement specs prohibit UI drawing, strokes, backgrounds, and input through the hinge and place mock labels outside the canvas.
5. **Done in the spec.** The right panel holds both full answer cards and the single composer. The left scoreboard only summarizes each lane.
6. **Done in the spec.** An in-bounds, labeled Settings button replaces the clipped gear, stays visible during pairing, and changes to Close while Settings is open.
7. **Done.** Pairing frames name the example computer, label the illustrative code, disclose the trust being granted, and keep both explicit actions.
8. **Done.** The stock flat string, its interpretation and the assumed OPOS layout have separate labels. Single and folded-back cite the direct evidence.
9. **Done.** The output is the accepted OPOS target. Per-half blanking is a hardware dependency, with the stock attribution and contradictory power reading qualified.
10. **Not done in full.** Source commits, dated snapshots and this job's device and branch activity are recorded. The old mock post-check receipt is unavailable and this job produces no mocks.
11. **Done.** Ledger replaces the v0 visual system. Settings gets explicit token replacements and Jaryo fills only gaps in the staged Ledger sizes.
12. **Done.** Host, Android device and OPOS candidate evidence are scoped to their source reports. The historical lockout is absent from current-state claims.
13. **Done.** The single canonical Forget flow specifies both confirmations, the optional valid `pc.id`, and the Android backend caveat.
14. **Done.** The brief labels return focus and the native pairing notice as assumed. The Settings sketch and frame include Wi-Fi, power and the Close control.
15. **Done.** The kiosk text-input and external input-method roles are distinct, and panel geometry, 48 dp targets, and scale assumptions are explicit.
16. **Done.** The posture table and open question use the same no-window Peek default. Maintenance and diagnostic visibility is gated by installer/backup readiness.
17. **Done.** The brief distinguishes lead and optional lanes, keeps the compact computer-first order, and describes the reference's table separator and header handling.
18. **Done.** The generic and two panel backlights are distinct. Backlight and gauge mappings are unknown. The stock battery disagreement remains explicit.
19. **Done.** Each document has one H1 with consistent section levels.

## Source corrections and unsettled items

- The posture oracle's closed angle band alone yields Peek with both halls false and no retained band. It needs a closed Hall assertion and an angle below 15° to report Closed. No threshold or timing in that oracle is a hardware measurement.
- The shell uses a full-output GPU Link rectangle plus a hinge dark mask in Spanned and Unknown. The layout oracle returns a no-draw rectangle only for span, and Settings core suppresses Unknown entry. The final policy remains Q1 in the brief.
- The 8:20 PM change requires the On-device model toggle and Clear history. The merged Settings code lacks both controls. The proposed expanded deletion scope includes Notes and saved rewrites, and the proposed Rewrite default is on the Duo. This supersedes the conflicting round-3 suggestions.
- No live model-file copy at enrollment is established by the native draft. Its protocol helper and health packaging do not establish working pairing persistence. Native disclosure and identity integration remain open.
- Final posture/entry behavior, keyboard implementation, source copy, storage, local inference, power controls, theme and maintenance decisions are tracked in the brief. Peek capture and target device measurements remain pending.
- Fresh v1 review and rendered mockups are pending. No Jev receipt was generated for this offline, document-only job.

## Review fixes (7 Dec)

Codex (GPT-6) wrote these revisions.

1. **Done.** Marked Clear history and On-device model as required by the scope change in Settings and frame 05.
2. **Done.** Used “Clear history and notes” for the proposed scope, named all records in the confirmation, and asked in Q6 whether Notes and saved rewrites are included.
3. **Done.** Restored the model-file clause in the brief and pairing frames. Q4 names `GET /v1/models/H` and leaves native transfer and retention open.
4. **Done.** The posture rule preserves the request and its expiry, blocks Allow during unknown posture, and restores a still-pending prompt on the active panel for explicit approval.
5. **Done.** Used 56 sp on both Duo layouts. The smaller source role applies to the Android cover.
6. **Done.** Calculated Stroke contrast on all four bases. Selection fill requires a higher-contrast control boundary.
7. **Done.** Matched lane order within each frame, annotated active on-device examples, tied frame 08 Refresh to the disconnected computer, and fixed the bounds code span and frame 02 action inset.
8. **Done.** Q3 names the split keyboard alternative and explains the one-panel recommendation.
9. **Corrected in Job 3.1.** Cited supplied source-file paths, identified the pre-Ledger snapshot, and marked revision associations unverified.
10. **Done.** Opened the brief with the unbuilt v1 target and made the done criteria generic with their statuses preserved.
11. **Done.** Matched the `ledger_dark_theme` string exactly.

## Mockup layout rebuild (7 Dec)

Codex (GPT-6) wrote the revised documents and HTML. The changes below apply to the offline mockups.

- Moved the bottom tabs under the Ask composer and kept a single navigation bar on the interaction panel. Dual Ask pairs full, computer-first answer cards with selectable History. Single Ask shows the full cards.
- Named the computer in link status and showed cable loss with a disabled Refresh and a reconnect instruction.
- Rebuilt pairing around two comparison steps, a 56 sp code, matching disclosure, and equal Allow and Not now actions. Added Info with the saved identity and both Forget confirmations.
- Reworked Settings with navigation and switch indicators and a separate Clear history and notes confirmation. The other panel shows current device information.
- Reworked Notes and Rewrite with named editors, bottom actions, explicit Run on and Style selections, the plain-text send notice, and Before and After. Added a generic letter keyboard to the focused Ask frame.
- Updated the region plan and recorded the recommended panel arrangement once in Q10. Existing Q4, Q5 and Q6 retain the trust, source-label and deletion choices.

## Final mockup review rebuild

Codex (GPT-6) wrote this revision.

- Fixed the single note editor's overlapping fields. Both editors show the note name in the Title field and enable Save only for an edit.
- Added tappable History entries to dual and single Ask and labeled Rewrite “Notes › Rewrite”.
- Put the illustrated keyboard on the left in dual Ask and kept the question, answers and focused composer on the right. Hid the tabs while typing.
- Kept the two sourced Forget steps. “Review removal” opens “Forget Example computer?”, with the effect on an active answer and instructions for pairing again.
- Matched the Settings panel backgrounds and replaced the appearance copy with history storage, paired-computer and on-device model facts plus the connection status.
- Added the third pairing step, a short single-panel instruction and a compact dialog with equal Allow and Not now actions.
- Added the source, model name and timing line to Rewrite results and increased the space before Style.
- Clarified disabled Refresh, removed answer-card scrolling, showed Available as status and linked the Info Off row to its setting.

## Job 3.1 (8 Dec)

Written by gpt-6-astra via Codex CLI on 2026-12-08. This section supersedes earlier descriptions of the affected mock states.

- Made Clear history explicitly required for v1, with a Settings control and Cancel/Clear confirmation. Kept the expanded Notes/Rewrite deletion scope, adapter and storage guarantees proposed. Recorded #332 as merged while retaining its missing Clear history and model-switch implementation.
- Replaced unsupported image observations with Ledger source-file facts or design recommendations; marked model labels illustrative. Added supplied source paths and unverified revision associations. The owner’s GitHub findings are attributed, not independently checked here.
- Set the six affected live/saved Duo cards to Off without Done, timing or answers; kept computer answers and Rewrite’s “Not measured · 16 words”.
- Extended the keyboard upward to five rows with Shift, backspace and punctuation, keeping 48 × 48 keys, a 248 px Space bar and a 96 px Return key.
- Marked all ten existing question defaults deferred by the owner without changing their content. Corrected the unsafe free-pool suggestions; ignored the truncated layout proposal.
- Kept REVIEW-astra.md byte-for-byte unchanged, preserved Ledger values, embedded fonts and the mockup label. Recorded the offline checks in NOTES.md. Browser rendering/screenshots and Duo touch remain unverified; screenshot jury scores are Not measured.

**Job 3.1 fix round (8 Dec)** — gpt-6-astra via Codex CLI: clarified the required history-only control versus Q6’s proposed, deferred expansion without changing its default; replaced job-local source paths; included and reran the checks, and corrected verification links and lane review locations.
