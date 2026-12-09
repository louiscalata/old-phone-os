# OPOS UI design v3 (draft)

This is a design draft for OPOS v1 (Rust-first Wayland kiosk for Surface Duo gen 1). Nothing here is implemented or measured on a device.

The folder holds the [design brief](DESIGN-BRIEF.md), [design tokens](DESIGN.md), [mock spec](MOCK-SPEC.md), [changes](CHANGES.md), [notes](NOTES.md), [offline mockup gallery](mock.html), local browser renders in `renders/`, repeatable checks and a v2 baseline in `checks/`, and historical reviews in `reviews/`.

Open `mock.html` directly in a browser; no server or network is required. The gallery uses illustrative values. See [NOTES.md](NOTES.md) for frame fragments.

From this folder, run:

```sh
python3 checks/check_mock.py
```

From the repository root, run `python3 docs/opos-ui/checks/check_mock.py`. Python 3 uses only its standard library and writes `checks/check-results.json`. These are static CSS geometry and content checks, not browser or device measurements.

- Clear history is required for v1 (owner decision, 2026-12-05) and sits in Settings behind a confirm dialog, but it is not yet in the merged Settings v1 (#332, `af94cd1`).
- Q1–Q10 are DEFAULT (deferred by owner).
- Browser renders in `renders/` were captured locally with headless Chrome; the screenshot jury and Duo touch are NOT_RUN. These supplied images show the mockup, not the running app; no browser capture was rerun for this package.
- Daybreak reviewed v3: SHIP, with one minor (the check-path issue), fixed here. Earlier Astra v1 and Daybreak v2 FIX_FIRST findings are fixed. See the historical [Astra](reviews/REVIEW-astra.md), [Daybreak v2](reviews/REVIEW-daybreak-v2.md), and [Daybreak v3](reviews/REVIEW-daybreak-v3.md) reviews.

Written by gpt-6-astra via Codex CLI. Historical review paths are normalized for publication; verdicts are retained. The v2 brief has citation-path cleanup only, with its ten default question lines preserved.
