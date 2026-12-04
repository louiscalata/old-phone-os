<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Daily phone gaps

What main already has, set against a short list of everyday phone jobs. Read from the source. Nothing in this note was run on a Surface Duo. Every on-device check is **NOT_RUN**.

Page size depends on the source revision and enabled features. The November 12 development record in [ROADMAP.md](../ROADMAP.md) reports 101,895 bytes with volume and the existing switches enabled; this is a recorded local result, not a phone-performance measurement. Use [ui-byte-ledger.md](ui-byte-ledger.md) to measure the current checkout against the 102,000-byte gate.

Historical figures recorded in `5905ea3a` on November 10: `web.page()` was 99,973 bytes, or 99,988 bytes with `OPOS_SPAN=675,42`. The served home page was 100,202 bytes with no switch, 101,249 bytes with the six switches, and 101,317 bytes with `OPOS_APPS=clock,contacts,notes,calc` added. These figures describe that revision only.

## Already on main

The Duo image drop-in `packaging/duo-os/opos-apps.conf` names `clock,contacts,notes,calc,calls,convert,notices`. The demo and the postmarketOS build leave `OPOS_APPS` unset. Phone, Messages, and Lock are part of the main page.

| Piece | What the source does |
|---|---|
| Clock and alarm | `/clock`: alarms, one timer, a stopwatch, and a bedside clock. The timer is one countdown in whole minutes and is stored with the alarms. The stopwatch runs in the page and is cleared when the page is closed. A ring plays six short beeps through `paplay` (`alarm_sound.py`), ending within 24 seconds, and Stop ends them. Hearing it on a phone is NOT_RUN. |
| Calculator | `/calc`. Arithmetic runs in the page. Nothing is stored. |
| Converter | `/convert`. Length, mass, volume and temperature with fixed factors. The native Converter runs the same conversion code locally and falls back to `/api/convert` if that code cannot load. |
| Contacts | `/contacts`. A local book, search, and vCard import and export. Call and Text on that page say the call is practice and that nothing was sent. |
| Notes | `/notes`. Plain text files on the phone. |
| Phone | Calls and texts use the simulated modem by default. The opt-in oFono adapter handles outgoing calls and SMS when `OPOS_CALLS=1`. See [Calls and messages through oFono](duo-ofono.md). |
| Notices | `/notices`. A local list of notices and a quiet-hours control. |
| Music | `/music`. Plays local files when `OPOS_APPS` names `music`. |
| Memos | `/memos`. Records local voice memos through the browser microphone when `OPOS_APPS` names `memos`. |
| Lock | A lock screen with the time, the battery line, and Call. An optional PIN (`OPOS_LOCK=1`) is enforced only when that variable is set; the browser page then shows a digit pad and app reads are withheld while locked ([apps.md](apps.md)). No screen sets a PIN yet. |
| Battery | Home, the lock screen, and the battery panel already show level, charge, and time left. This is not a gap. |

## Gaps

A gap fits the ethos when it is a plain local tool, keeps its own data on the phone, and does not add an account. The policy preserves simulated calls, messages and alarms; this does not establish working phone service. Anything that needs a new Debian package or a new service is listed here and is not built.

| Gap | Fits | New package or service | This round |
|---|---|---|---|
| Real calls and SMS | Yes. Calls and messages are the essential work. | The source has an adapter for the existing oFono service. | Outgoing calls and SMS are opt-in. On-device verification remains NOT_RUN. Incoming service remains a gap. |
| Call log | Yes. A local list of calls recorded at the modem boundary. | No. | Implemented at `/calls`, enabled by `OPOS_APPS=calls`. Up to 200 local entries, incoming/outgoing/missed, contact name at start, connected duration, Practice/Real labels, callback through Phone, confirmed clear, and API missed count. Current modem is simulated. Every on-device check is NOT_RUN. |
| Flashlight | A pocket light fits. | The LED is a kernel path, not a package in this tree, and writing it is not approved. A white screen would need no package and is a poor stand-in. | Listed only. |
| Timer and stopwatch | Already in Clock. Not a gap. | No. | Do not add a second one. |
| Battery readout | Already on the phone. Not a gap. | No. | None. |
| Storage readout | Yes. One factual line for free space, from the standard library. | No. | Implemented in the native shell only. Settings shows one line such as "Storage: 12.3 GB free of 52.1 GB" for the home folder (`shutil.disk_usage`), in decimal GB/MB. It is read once each time Settings is opened and never in the background. A failed read shows "Storage: unknown". Formatting is `logic.storage_line`, tested on the Mac. The browser interface has no storage line. On-device check NOT_RUN. |
| Do Not Disturb | Only if calls, messages, and alarms still come through. A switch that hides optional noise can stay local. | No. | Not this round. |
| Unit converter | Yes. The same kind of tool as the calculator. | No. | Implemented in the browser and native shell, enabled by `OPOS_APPS=convert`. Every on-device check is NOT_RUN. |
| Music | A local player fits. | Uses the browser's existing audio support. | Implemented as an optional app. Speaker playback on the phone remains NOT_RUN. |
| Voice memos | Local recordings fit. | Uses the browser microphone on the Memos page. | Implemented as an optional app. Microphone capture on the phone remains NOT_RUN. |

The local Calendar is available when `OPOS_APPS` names `calendar`. Calendar, Music and Memos are off in both image configurations.
