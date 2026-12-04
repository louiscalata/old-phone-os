# Local repository checks

Run `python3 -B guard/check.py` from the root of a Git checkout. It scans tracked files and unignored untracked files in the working tree. The optional pre-commit hook checks staged changes and reads repository-wide metadata from the index. The optional pre-push hook runs the working-tree check. Enable the hooks with `git config core.hooksPath .githooks`. These are project-maintained static checks; they cannot certify eligibility, rights, model identity or compliance with an event's official rules. The source includes adopted work written by non-Meta models; that mixed authorship is disclosed in [WORK-BY-MODEL.md](../WORK-BY-MODEL.md).

| Local check | What it examines |
|---|---|
| Commit window | For submission history, both Git timestamps must be at or after October 26, 2026 at 19:00 UTC, and the committer timestamp must be at or before November 5, 2026 at 02:00 UTC. |
| Provenance | Each submission commit needs a final `Provenance:` trailer whose ID appears alongside a Meta model name on a line in `docs/provenance.md`. |
| Runtime routing text | Non-Meta names and URL hosts in selected runtime/deployment/install sources. It does not observe actual network traffic or server weights. |
| Source overlap | Configured historical source roots, when a private `guard.json` exists. Missing configuration is reported; no public export contains private root paths. |
| Privacy and secrets | Static patterns for credentials, private paths/addresses and configured identifiers. A clean scan is not a guarantee that all sensitive content was found. |
| Dependencies and licensing | Declared dependency-license labels in `guard/deps.json`, GPL markers in `LICENSE`, SPDX headers in the first three lines of Python, shell, PowerShell and hook files (`#`) and `.mjs` files (`//` or a one-line block comment), and the presence of `NEW-WORK.md`; it does not substantively audit notices or source scope. |
| Artifacts | Disallowed device/vendor blobs and oversized tracked files. |

## Submission history

The recorded public snapshot is `bb9c8469f1077b898898da0a4245ddab34a35e87` (November 3, 2026). The event range consists of that commit and its ancestors. It is a root commit, so the range contains one commit. [Changelog](../CHANGELOG.md) · [Provenance](../docs/provenance.md)

Follow-up and maintenance commits have no event window or provenance-trailer requirement. A shallow checkout that lacks the snapshot reports that event history was skipped and runs the file checks. Use a checkout containing the snapshot to verify the event rules. The guard makes no network requests.

## Commit messages

This example shows the trailer format used for the submission history. Git reads the trailers from the final block after a blank line.

```text
Describe the change

Explain its scope and checks.

Provenance: <id>
Co-Authored-By: Name <co-author-email>
```
