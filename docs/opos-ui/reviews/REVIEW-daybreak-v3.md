SHIP

| Item | Status | Evidence |
|---|---|---|
| 1. Clear history required | FIXED | historical source `scope-2020-change.md:3,7`; `docs/opos-ui/DESIGN-BRIEF.md:7,129–134`; `docs/opos-ui/mock.html:258–260` |
| 2. Unsupported screenshot claims | FIXED | `docs/opos-ui/DESIGN-BRIEF.md:23,35,43,185,187–188`; `docs/opos-ui/MOCK-SPEC.md:3,14`. Remaining capture references are sourced historical evidence, pending work, or explicit statements that rendering was unverified. |
| 3. Snapshot provenance | FIXED | All six requested pins have repository paths and locally state that revision association is unverified: `docs/opos-ui/DESIGN-BRIEF.md:13,43,45,57,88,102`; `docs/opos-ui/DESIGN.md:5,80`. |
| 4. Model-state consistency | FIXED | Q7 defaults Off at `docs/opos-ui/DESIGN-BRIEF.md:164`; Settings is Off at `docs/opos-ui/mock.html:259`; live and saved Duo cards are Off without answers at `docs/opos-ui/mock.html:180,216,337–341,402`. |
| 5. Keyboard completeness and geometry | FIXED | `docs/opos-ui/MOCK-SPEC.md:97`; `docs/opos-ui/mock.html:153–157,390–395`. Shift, Delete and punctuation are present; measured key minimum is 48 × 48 CSS px and every key fits the left panel. |
| 6. Rewrite timing unmeasured | FIXED | `docs/opos-ui/MOCK-SPEC.md:83`; `docs/opos-ui/mock.html:301` retains “Not measured · 16 words.” |
| 7. Q1–Q10 deferred defaults | FIXED | `docs/opos-ui/DESIGN-BRIEF.md:156–167`. All ten contain “DEFAULT (deferred by owner),” and their complete lines are byte-for-byte equal to v2. |

## New finding

1. **MINOR — the newly included verification bundle is not runnable or linked correctly.**

   - **File:** `docs/opos-ui/NOTES.md:36–39,47–49`; `docs/opos-ui/checks/check_mock.py:2,13–15,191,214–215`
   - **Wrong:** Notes links to files beside `NOTES.md`, but they are under `docs/opos-ui/checks/`. The checker uses its own directory as `ROOT`, so the supplied command fails looking for `docs/opos-ui/checks/mock.html`; its v2 source path is also wrong for this package. The recorded search commands still name the former job output directory.
   - **Evidence:** Running `python3 docs/opos-ui/checks/check_mock.py` produced `FileNotFoundError` at line 15. Seven Markdown artifact links in Notes have missing targets.
   - **Smallest fix:** update the links and command for `checks/`, correct the checker’s draft and `checks/baseline-v2/` roots, then regenerate both JSON result files using those current paths.

No other new UI/content defect was found. The v3 HTML is byte-for-byte identical to the reviewed v2 mock.

## Fix round for `REVIEW-daybreak-v2.md`

| Earlier finding | Status | Evidence |
|---|---|---|
| MAJOR — Q6 and mock specified different destructive behavior | FIXED | `docs/opos-ui/DESIGN-BRIEF.md:156,163` and `docs/opos-ui/MOCK-SPEC.md:71` now explicitly say the required frame is history-only and does not implement the proposed, deferred Q6 expansion. `docs/opos-ui/mock.html:258–260` consistently uses Clear history and saved questions/answers only. |
| MINOR — job-local source paths | FIXED | private source staging paths has zero matches in the six deliverables. Replacements appear at `docs/opos-ui/DESIGN-BRIEF.md:13,43,45,57,88,92,102,134,185` and `docs/opos-ui/DESIGN.md:5,80`. |
| MINOR — verification artifacts and review filename | PARTLY FIXED | The three artifacts now exist under `docs/opos-ui/checks/`, but the links and executable paths are broken as described above. `docs/opos-ui/NOTES.md:28` still names external `REVIEW-astra.md`; the requested `REVIEW-astra-v1.md` was not supplied, so its contents and integrity could not be checked. |

Regression: the verification-artifact relocation introduced broken links and a non-runnable checker. No mockup regression was found.

## Checked and not checked

I independently reran the checker logic in memory with only its package paths corrected: 20 fragment states, 144 distinct positioned boxes, 330 visible instances across 51 panel views, and 33 keyboard keys produced zero static bounds, overlap, or hinge-crossing findings.

Browser rendering could not be checked because the browser access host was unavailable and the restricted environment would not permit a local HTTP server. Text wrapping, visual overflow, live interactions, screenshot-jury scores, Duo touch, and backend behavior are therefore **Not measured**. Live GitHub status and revision associations were not independently checked.
_Publication note (2026-12-08, gpt-6-astra via Codex CLI): historical verdict and findings retained; path references normalized for publication. Source basenames identify review-time evidence not included here. Line numbers refer to the reviewed versions. This is not a new review._
