FIX_FIRST

| Item | Status | Evidence |
|---|---|---|
| 1. Clear history required | FIXED | historical source `scope-2020-change.md:7`; `docs/opos-ui/DESIGN-BRIEF.md:7,129–134`; `docs/opos-ui/mock.html:258–260` |
| 2. Unsupported screenshot claims | FIXED | `docs/opos-ui/DESIGN-BRIEF.md:13,17,92,185`; `docs/opos-ui/MOCK-SPEC.md:3` |
| 3. Snapshot provenance | FIXED | `docs/opos-ui/DESIGN-BRIEF.md:13,43–45,57,88,102`; `docs/opos-ui/DESIGN.md:5,80` |
| 4. Model state consistency | FIXED | `docs/opos-ui/MOCK-SPEC.md:29,51,59,87,97`; `docs/opos-ui/mock.html:179–180,215–216,336–341,401–402` |
| 5. Keyboard completeness/geometry | FIXED | `docs/opos-ui/MOCK-SPEC.md:97`; `docs/opos-ui/mock.html:153–157,390–395` |
| 6. Rewrite timing remains unmeasured | FIXED | `docs/opos-ui/MOCK-SPEC.md:83`; `docs/opos-ui/mock.html:301` |
| 7. Q1–Q10 deferred defaults | FIXED | `docs/opos-ui/DESIGN-BRIEF.md:156–167`; compared with `docs/opos-ui/checks/baseline-v2/DESIGN-BRIEF.md:156–165` |

## New findings

1. **MAJOR — Q6 and the mock specify different destructive behavior.**  
   `docs/opos-ui/DESIGN-BRIEF.md:163` recommends the deferred default **Clear history and notes**, while `docs/opos-ui/mock.html:258–260` and `docs/opos-ui/MOCK-SPEC.md:71` show **Clear history** deleting only questions and answers. The owner-required baseline is supported by historical source `scope-2020-change.md:7`; the broader behavior is only proposed in historical source `AMENDMENT-01-PROPOSED.md:40`. A builder cannot tell which confirmation and deletion scope to implement.  
   **Smallest fix:** retain the required history-only frame, but add a clearly labeled proposed Q6-default variant for “Clear history and notes,” or otherwise explicitly resolve which frame implements the deferred recommendation.

2. **MINOR — Public documents contain broken job-local source paths.**  
   Examples include private source staging references at `docs/opos-ui/DESIGN-BRIEF.md:7,13,43` and `docs/opos-ui/DESIGN.md:5,80`. Those paths do not resolve from the reviewed package root and would not exist in the public repository.  
   **Smallest fix:** replace them with target-repository paths or stable repository links.

3. **MINOR — Verification evidence links are missing.**  
   `docs/opos-ui/NOTES.md:36–39` cites a job-local checker path, `check_mock.py`, `check-results.json`, and `text-check-results.json`; none is supplied. It also names nonexistent `REVIEW-astra.md` at line 28, rather than `REVIEW-astra-v1.md`.  
   **Smallest fix:** include the referenced artifacts or remove the links and correct the review filename.

Static geometry checked: 144 positioned boxes across 20 fragment states had zero bounds, nested-containment, hinge-crossing, or sibling-overlap findings. No explicitly positioned interactive control was under 48 × 48; the 33 keyboard keys fit their panel.

Browser rendering was not checked because the browser host was unavailable. Text wrapping/visual overflow, screenshots, screenshot-jury scores, Duo touch, and live backend behavior are therefore **Not measured**.
_Publication note (2026-12-08, gpt-6-astra via Codex CLI): historical verdict and findings retained; path references normalized for publication. Source basenames identify review-time evidence not included here. Line numbers refer to the reviewed versions. This is not a new review._
