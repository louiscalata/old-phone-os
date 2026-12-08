# OPOS mockup notes

gpt-6-astra via Codex CLI wrote this rebuild. Open [mock.html](mock.html) for the offline gallery. Append a fragment to isolate a view. [MOCK-SPEC.md](MOCK-SPEC.md) records the frame bounds and wording. The panel plan is in [DESIGN-BRIEF.md](DESIGN-BRIEF.md).

| Fragments | View |
| --- | --- |
| `#f1`, `#f3` | Dual and single Ask with History entries |
| `#f2`, `#f4` | Dual three-step pairing and concise single-panel pairing |
| `#f5`, `#f5b`, `#f5-model` | Dual Settings, Clear confirmation and the On-device model setting linked from Info |
| `#f6`, `#f9`, `#f9a`, `#f9b` | Dual Notes, single notebook and single editor |
| `#f7`, `#f7b` | Notes › Rewrite result and ready state |
| `#f8`, `#f8b`, `#f8c` | Saved questions with the cable out |
| `#f10` | Dual Ask with the keyboard on the left and the focused composer and answers on the right |
| `#f11`, `#f11b`, `#f11c` | Info, Review removal and the named Forget confirmation |

The supplied design brief requires two Forget confirmations, and the supplied `forget_pc_*` strings document the two Android steps. The first action now reads **Review removal**. **Forget Example computer?** explains the effect on an answer in progress and how to pair again, with **Cancel** and **Forget**.

The Rewrite example has a model name, a word count from the displayed text and the timing label **Not measured**. Editing either note field enables Save. Reverting or saving returns the mock editor to Saved. Its saved values last for the current page session. The single-panel History and Rewrite links open the existing dual examples. Pairing, Forget, Clear, Send and inference controls illustrate their product states.

## Prior rebuild verification (recorded)

- The Python box check passed for all 20 fragment states and the gallery. It checked 330 visible instances of positioned boxes across 51 panel views for overlap and bounds. It also checked the editor field order, panel allocation, pairing copy and action order, 64 fragment links, seven empty hinges and four embedded fonts against the supplied files.
- A JavaScript check exercised the edit, revert and Save states in both editors and confirmed that the Info fragment invokes focus on the model setting.
- Browser rendering and screenshot review remain unverified. Headless Chrome exited before loading the file, and the local WebKit content process terminated. Duo touch behavior and live operations were untested.

## Job 3.1 (8 Dec)

Written by gpt-6-astra via Codex CLI on 2026-12-08. The prior job copied all seven v1 files before editing. The historical review was unavailable to that fix round; it is now packaged as `reviews/REVIEW-astra.md`.

- Clear history is required in Settings and opens Cancel/Clear confirmation. The merged #332 code still lacks it and the model switch. Only the expanded deletion scope, adapter and storage guarantees remain proposed. Q6’s existing broader default is retained as deferred; the mock depicts the required history-only control.
- Removed unsupported image observations, cited supplied source files and qualified revision associations. The strings establish labels, not tab placement or combined column headers. Model names are illustrative.
- Set the six Ask/History Duo cards to Off with no Done, metric or answer; preserved the six computer results. Added Shift, backspace, comma, period and question mark to the five-row keyboard. Space remains 248 px wide; Return remains 96 px. Preserved Rewrite’s “Not measured · 16 words”. Marked Q1–Q10 deferred without changing default content.

Checks run for this job:

- `python3 checks/check_mock.py`: PASS. Checked all 20 fragment states plus the gallery: 144 distinct positioned boxes, 330 visible positioned-box instances across 51 panel views, and 33 distinct keyboard keys (66 visible instances). Zero overlap or bounds errors. Nested controls were checked against their containing boxes and panel; intentional ancestor containment was excluded from collision failures.
- Keyboard border boxes calculated from the actual CSS grid/flex dimensions: minimum 48 × 48 CSS px; all keys fit `(12, 448, 516, 256)` within the 540 × 720 left panel. No positioned box or key crosses the hinge. These are static CSS calculations, not browser measurements of rendered pixels or text. Full per-state counts and key rectangles are in [check-results.json](checks/check-results.json); the repeatable check is [check_mock.py](checks/check_mock.py).
- Content/integrity checks: PASS. Six Off Duo cards, six completed computer cards, unchanged Rewrite timing, ten default contents preserved, four embedded fonts and script bytes preserved, matching script CSP hash, no external resources, unchanged mockup labels. Review-file integrity was recorded by the prior job; it cannot be rechecked from this job’s supplied files. Revision citations in editable design documents have source paths and an unverified qualifier.
- `rg --pcre2 -n` claim searches: PASS, zero matches for unsupported image-observation claims and zero matches labeling the Clear history control proposed or optional. Searched all six editable deliverables, including HTML. Also reviewed the broader `rg -n -i "clear history|proposed"` results: remaining proposals concern expanded deletion scope, adapter/storage, disclosure or other features. Exact search commands and results are in [text-check-results.json](checks/text-check-results.json). The historical review describing the defects was unavailable to that job; see the packaged `reviews/REVIEW-astra.md`.

Browser rendering and screenshots of the revised mockups remain unverified. The earlier browser failures above are prior-job records; no browser was run in Job 3.1. Duo touch, real Clear execution, backend integration and live inference remain unverified. Screenshot jury scores: Not measured. All work stayed offline; no git, PR, device contact or external lane-board update was performed.

## Job 3.1 fix round (8 Dec)

Written by gpt-6-astra via Codex CLI. The required Clear history confirmation deletes saved questions and answers only; Q6’s unchanged broader default is proposed and deferred. The HTML is byte-for-byte identical to supplied v2.

- `python3 checks/check_mock.py`: PASS on 2026-12-08. 20 fragment states plus the gallery; 144 distinct positioned boxes, 330 instances across 51 panel views; 33 keyboard keys, minimum 48 × 48 CSS px; zero bounds or overlap errors. The six Off Duo cards, five-row keyboard, Rewrite “Not measured”, ten deferred defaults, fonts and script are preserved.
- Verification artifacts are included here: [check_mock.py](checks/check_mock.py), [check-results.json](checks/check-results.json), [text-check-results.json](checks/text-check-results.json). The checker now compares against the packaged v2 baseline and accepts repository source paths while retaining the unverified revision checks. Historical lane REVIEW files were not supplied; their integrity is Not measured in this run.
- Source-path search: zero job-local source-path matches in the editable documents. Unsupported capture-claim search: zero matches. Broader screenshot search retains the honest mockup label and statements of absent or unverified rendering evidence; stock hardware capture references remain historical or pending. Exact searches are recorded in [text-check-results.json](checks/text-check-results.json).
- Browser rendering, screenshots, screenshot jury and device behavior: Not measured in this fix round. Jev was not run because its external service and ledger are outside this job’s offline, directory-only scope.

## Public docs package (2026-12-08)

Written by gpt-6-astra via Codex CLI. Daybreak v3's minor check-path finding is fixed: documents resolve from this folder, the v2 baseline from `checks/baseline-v2/`, and results go to `checks/check-results.json`. Check logic is otherwise unchanged.

| Working directory | Command | Result |
| --- | --- | --- |
| `docs/opos-ui/` | `python3 checks/check_mock.py` | PASS, exit 0 |
| Repository root | `python3 docs/opos-ui/checks/check_mock.py` | PASS, exit 0 |

Both runs produced identical results: 20 fragment states plus gallery, 144 distinct positioned boxes, 330 instances across 51 panel views, 33 keys (66 instances), minimum 48 × 48 CSS px, zero bounds or overlap errors. The mock HTML and supplied PNGs are unchanged. The baseline brief only has source citation paths and its relative design link normalized; all ten default question lines are unchanged.

Historical rendering limitations above describe earlier jobs. The supplied `renders/` images were captured locally with headless Chrome, as recorded by the package handoff; this job copied them without rerunning a browser. They depict the offline mockup. Screenshot jury and Duo touch are NOT_RUN; device measurements and jury scores are Not measured.

Historical reviews are included in `reviews/`, including `reviews/REVIEW-astra.md`. Their publication notes disclose path normalization; findings and verdicts remain historical. The checker does not verify review integrity. No Claude authoring or review was performed for this package.
