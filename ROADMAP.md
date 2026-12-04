<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Roadmap

Documentation reconciled on November 13, 2026 against source revision
`2c84394ccd8909ad8eb32f991e671059b4521295`. Dated observations below retain
their original scope. Plans are intentions, not promises.

## Working today

- Battery governor: Normal, Saver and Critical modes from battery level, battery health,
  temperature and a daily goal; simulated calls and messages stay allowed in every mode.
  Task pauses are simulated; the rules do not stop other applications.
- Helper with Meta Muse Glimmer 30B on your own computer: supports Why?, Plan and Ask using plain
  facts about the phone. In the final November 3 desktop capture, all four Ask and all four Why?
  requests returned Muse Glimmer within 115 s, with no fallback. Ask took 51.699/53.077 s in dark
  appearance and 42.914/44.782 s in light; Why? took 66.549/60.696 s in dark and 63.853/78.651 s
  in light. These are UI response times, not pure inference or on-phone measurements. See the
  [README capture table](README.md#muse-glimmer-answering). A background advisor may pause extra
  non-essential tasks, never fewer.
- Offline floor: every decision and fallback answer works with no model running.
- Desktop demo with a simulated battery, calls and texts (`?demo=1` simulator controls).
- Everyday apps index at `/apps`, only when `OPOS_APPS` names an app ([docs/apps.md](docs/apps.md)). With the variable absent the main page is unchanged. The Duo image names Clock, Contacts, Notes, Calculator, Call log, Converter and Notices (`clock,contacts,notes,calc,calls,convert,notices` in `packaging/duo-os/opos-apps.conf`). App data stays in local files. Alarms wait while the clock is unknown. An alarm ring shows on screen and plays six short beeps through `paplay`, ending within 24 seconds; Stop ends them. The image recipes do not add `paplay`; without it the alarm shows on screen only. Hearing the tone on a phone is NOT_RUN. Vibration stays off.
- Calendar is a local page when `OPOS_APPS` names `calendar`. The Duo image does not name it. Reminders follow the alarm rules and do not write alarms. The lock line is a time, with no title. Nothing here has been run on a phone.
- Music is a local page when `OPOS_APPS` names `music`. It plays files on the phone and pauses on a hard battery floor. The sleep timer is the Clock timer. Speaker playback on a phone is not verified.
- Voice memos are a separate page when `OPOS_APPS` names `memos`. Recording uses the browser microphone and no new package. Microphone capture on a phone is not verified.
- Camera: research only ([docs/camera-spike.md](docs/camera-spike.md)). No still has been captured. No camera code.
- Setup wizard, per-user installer for macOS and Linux, and postmarketOS packages
  (`opos`, `postmarketos-ui-opos`) that start OPOS as a full-screen kiosk. The kiosk runs the
  same server as the desktop demo, with the same simulated battery, calls and texts: it does not
  read the phone's battery or use its modem yet. On November 3, 2026, an aarch64 image built from
  this tree reached the lock screen and Home in QEMU without a manual renderer override, using the
  packaged tinydm renderer hook. See [docs/pmos.md](docs/pmos.md) for that run and its limits; an
  image built from other source needs its own boot check. An earlier run that set the renderer by
  hand is historical.
- Surface Duo with OPOS as the web interface on Droidian ([packaging/duo-os](packaging/duo-os/README.md)): on November 7,
  2026 an image built from this repository's source (the revision is recorded on the image) ran on the owner's Duo, RAM-booted from a PC with no Android, and the
  owner confirmed on the screens that it was working. Logs read from the phone showed phoc on the
  hwcomposer backend (GLES on the Adreno 640) and OPOS reading the real battery from sysfs. One phone, one
  session, with the owner watching: the kernel must be RAM-booted from a PC each time.
  A power cycle can start Android. The [installation record](docs/duo-persistent-install.md) describes a boot into Android
  that left the OPOS root filesystem unreadable. Metadata encryption is the suspected cause.
  Preliminary installation gates G0–G3
  were reported run on November 12; a persistent-kernel start and later gates remain
  **NOT_RUN** ([installation record](docs/duo-persistent-install.md)).
- Surface Duo on stock Android ([docs/duo-android.md](docs/duo-android.md)): the same server runs under
  Termux with the real battery from Termux:API, and Llama 3.2 1B was timed at 17.7-18.4 generated tokens/s
  on the phone, on November 7, 2026, in one session.

## Simulated or not yet verified

- November 13 native Network screen ([NATIVE.md](packaging/duo-os/NATIVE.md#the-network-screen)): Settings in the
  native shell opens Wi-Fi and the radios through the server's existing `net_*` actions. This build has not been run
  on the phone. The owner's November 13 check on the Duo (real GTK, only the status and scan requests sent) was of the
  PC session's patch 0013, which this port changes: two-tap prompts, a greyed-out Wi-Fi switch while its state is
  unknown, `leave()` on a page change, a fresh status read after a change and per-action waits. Opening the screen, a
  real join, forget, disconnect, Wi-Fi off and on, a hidden network and the two-tap prompts remain **NOT_RUN** on the
  phone for this build; local stand-in toolkit tests do not establish them.
- November 14 image folder: the PC session reported on November 12 that Windows Storage Sense deleted the
  phone boot and recovery images kept in a temp folder (not re-verified on the Mac). The install docs now say
  to keep the images in a profile folder such as `%USERPROFILE%\opos-duo-images` and to verify SHA-256 before
  use, and `deploy/duo-opos-boot.ps1` names an `-ImageDir` or `-LogDir` under a temp folder before it touches
  the phone; it warns and still runs. Text tests and a PowerShell test of the folder check (skipped where no
  PowerShell is installed) are local work; the script on a Windows PC and on the phone is **NOT_RUN**.
- November 13 installer refusal changes: the Duo shell installer requires
  `--yes --erase-userdata`, readable non-empty images, computable SHA-256 hashes,
  matching optional image hashes and one device reporting the expected product
  before formatting. All device commands select that checked device, the pushed
  rootfs is compared with the hash that passed the check, TWRP is rehashed before
  its RAM-boot, and the boot image is rehashed in TWRP and again directly before
  the single final RAM-boot. The pmOS helper says up front that it does not flash,
  asks for no typed confirmation, and `--flash` refuses after its image check
  instead of running a flasher. Local stub tests cover refusal before writes;
  phone installation remains **NOT_RUN**. The Duo shell route still omits
  the misc brake and the full guarded installer preflight.
- November 12 volume-key consumer: reads 114 on `qpnp_pon` and 115 on `gpio-keys`
  independently and reports a bounded simulated volume in Settings and the top bar.
  No connected media/ringer mixer exists; sound is unchanged. The restartable root
  service publishes read-only runtime state for the web server. Fake-input and local
  integration tests do not establish phone behavior. Image build/verification,
  native systemd lifecycle, browser, phone and audible checks remain **NOT_RUN**.
  See [VOLUME.md](packaging/duo-os/VOLUME.md) for behavior and limits.
  Local verification on macOS with Python 3.15.2 and Node 24.22.2: 188 focused
  reader/web/UI regression tests passed (exit 0), plus 21 packaging tests (exit 0).
  The served page with volume and all existing switches is 101,895 bytes against
  the unchanged 102,000-byte gate. A broader image-verifier run still has two
  GNU `stat -c` fixture failures on macOS, reproduced with the unchanged baseline
  verifier prelude; five Linux-only checks were skipped. Shell syntax and
  `git diff --check` passed (exit 0). ShellCheck exits 1 with the same findings as
  baseline (one in the build script, 25 in the verifier). This is not a full-suite
  or CI Python 3.11/3.13 pass.
- November 12 power-key design: blank is a lease checked by a one-second select loop, with fresh panel reads,
  light on uncertainty and continued recovery for missing or unwritable nodes, including at startup. Restarts have
  no count limit and a three-second delay. Production-controller fake-tree tests are local work; phone behavior,
  native systemd lifecycle and image execution remain **NOT_RUN**. See [POWER.md](packaging/duo-os/POWER.md) for
  current results and limits.
- November 15 hinge angle and back mode ([NATIVE.md](packaging/duo-os/NATIVE.md#the-hinge-and-back-mode)): the native
  shell reads the hinge angle from the phone's sensor service (sensorfw), names the posture (closed, book, flat, tent,
  back) and, folded back, lights only the screen that faces you, chosen from the accelerometer. As reported by the PC
  session, one phone, one session, with the owner watching: the postures, the one-screen layout, taps, the flip-over
  switch and both screens lighting after the lid opens were seen on the phone with the code as an installed release.
  Idle CPU of the shell and the sensor service, peer-measured, clock ticks per 30 seconds: 93 and 45 with fixed polling,
  31 and 21 with adaptive polling, 20 and 0 with the lid closed; these are tick counts, not battery measurements.
  **NOT_RUN**: a dark screen ignoring touch, the Settings Hinge line on the glass, a cold boot with the delayed sensor
  start from `opos-sensorfwd-delayed.timer` (the image build installs it, 120 s after boot unless `/etc/opos/sensors-off`
  exists; no image with it has run on a phone), ten cold boots, and any other phone.
- Sensor service start (stage 1, [README.md](packaging/duo-os/README.md)): the image build installs
  `opos-sensorfwd-delayed.timer`, which starts `sensorfwd.service` once, 120 s after boot, unless `/etc/opos/sensors-off`
  exists; the file blocks future starts only. Checked by `verify-image.sh` and tests against the files, not on a phone.
  **NOT_RUN**: a cold boot with the timer, ten cold boots, a dark screen ignoring touch and the image run on the phone.
- The desktop demo and the postmarketOS kiosk both simulate the battery, calls and texts
  (`DrainSim` and `ScreenModem` in `src/opos/web.py`). Only the Surface Duo routes, started with
  `--live-battery`, read the phone's real battery (`LiveBattery`). Calls and texts are simulated by default.
  `OPOS_CALLS=1` selects the [oFono adapter](docs/duo-ofono.md) for outgoing calls and SMS. The Duo image ships with
  that flag unset. The separate ModemManager adapter (`src/opos/mm_modem.py`) remains unwired.
- The postmarketOS kiosk has not been tested on a physical phone. Earlier Surface Duo installs ran an
  older snapshot on Droidian; those notes are historical (see
  [docs/duo-usb-install.md](docs/duo-usb-install.md)).
- The Duo OS image has no measurement of inference speed, battery life or long-term stability.
  The repository records limited observations on one phone, including relayed November 12
  installation experiments that were not independently re-verified on the Mac. Permanent
  startup has not been achieved; every start still needs a PC. Failure fallback from the
  OPOS browser session to phosh and session switching have not been run on the phone.
- On-phone model inference: Llama 3.2 1B was timed on the Duo under Android (see above); Llama 3.2 3B has no
  phone-speed measurement, and nothing was timed on the Duo OS image.
- Windows install runs `install.ps1`, but the Windows runtime is untested.
- November 14 native shell lid blank fixes ([NATIVE.md](packaging/duo-os/NATIVE.md#the-lid)): with no saved
  brightness file, a panel whose `brightness` file is there but cannot be read is written its default (capped by its
  readable `max_brightness`) and stays listed as failed until a read shows it lit; an absent `brightness` file is never
  created. A `PowerSaveMode` of 1 to 3 that the shell refuses (the lid reads open) reads 0, because the screens stay
  lit. Local tests only; any lid close, blank or restore on the Duo remains **NOT_RUN**.
- November 14 native shell follow-ups ([NATIVE.md](packaging/duo-os/NATIVE.md#follow-ups-of-november-14)): the shell
  asks only `http://127.0.0.1:PORT` (`OPOS_SERVER_URL`; it no longer reads the Helper's `OPOS_LOCAL_URL`), draws no
  state without the server's answer about its PIN lock, says when a call's answer is missing, and looks again for a
  lid switch it lost. Checked with a stand-in toolkit only; all four remain **NOT_RUN** on the phone. The shell still
  has no PIN screen.
- November 14 PIN lock fixes (`OPOS_LOCK=1`, [docs/apps.md](docs/apps.md#while-the-phone-is-locked)): while the
  phone is locked, every app read and every write that stays allowed answers with the locked `/api/state` body; the
  Clock answer adds only whether an alarm is ringing and its time. The browser page has a PIN pad (`/pin.js`), and the
  lock screen comes off only after the server has answered that the phone is unlocked. A Lock request that was lost or
  refused is sent again before any status request or digits, the pad shrinks with narrow screens, and the wrong-PIN
  wait stops at 8 hours from the 15th wrong try on. The lock screen's missed-call count comes from the Call log app.
  The pad was run in node against a stand-in page; a browser and the phone are **NOT_RUN** (check D5 below: "The lock
  PIN works on the glass."). The native shell has no PIN screen; with the lock on, the browser is the interface.
- The [device-check runbook](docs/duo-device-checks.md) gives the preconditions, steps, expected observations, recovery
  and evidence for checks C01–C32 and C34. C33 covers a QEMU check on the PC. As in the device table below, Date stays
  empty and Result stays NOT_RUN until a phone run fills both.

## Public browser demo

The public demo entry link is [opos-demo-production.up.railway.app](https://opos-demo-production.up.railway.app).
The separate `opos.public_demo` entry point wraps the existing phone page in a
Jaryo landing and stores each visitor session in bounded, expiring memory. If
`OPOS_APPS=calls` is inherited and the state directory is writable, simulated
call records may persist in a shared `calls.json`; session expiry does not clear
that file. The deployed environment has not been checked here. Muse Glimmer
and every other model route are off there: public helpers use only battery rules.
Setup and host operations are unreachable. Railway configuration and
[operating notes](docs/public-demo.md) are included in this tree. This is a browser
simulation; the live deployment does not establish physical-phone use.

The public server uses the trusted proxy's right-most forwarded address for rate
limits and preserves sessions on cross-site landing visits. The final source also
includes the public Settings layout, battery history, app status, rules-helper,
simulator-control and link-checker fixes. Handler-level checks, native browser
checks and deployment observations remain separate evidence.

## On-device checks

These rows are the phone-features checks D1 through D12. Date stays empty and Result stays NOT_RUN until a phone run fills both, with an evidence link. The link in Evidence today is the feature pull request, not a device receipt (D12's has no number yet). No row here records a pass.

| ID | Check | Date | Result | Evidence |
|---|---|---|---|---|
| D1 | The alarm tone plays on the speaker and steps from 20 percent to 70 percent. | | NOT_RUN | [PR #28](https://github.com/louiscalata/old-phone-os/pull/28) |
| D2 | An alarm rings when it is due, and it stays silent while the clock is unknown. | | NOT_RUN | [PR #25](https://github.com/louiscalata/old-phone-os/pull/25) |
| D3 | Clock: save an alarm, snooze, stop, and open bedside. | | NOT_RUN | [PR #26](https://github.com/louiscalata/old-phone-os/pull/26) |
| D4 | Notes are still on the phone after a restart. | | NOT_RUN | [PR #29](https://github.com/louiscalata/old-phone-os/pull/29) |
| D5 | The lock PIN works on the glass. | | NOT_RUN | [PR #31](https://github.com/louiscalata/old-phone-os/pull/31) |
| D6 | Contacts stay on the phone, including a vCard brought in from outside. | | NOT_RUN | [PR #27](https://github.com/louiscalata/old-phone-os/pull/27) |
| D7 | Battery drain with the panels soft-blanked. | | NOT_RUN | [PR #36](https://github.com/louiscalata/old-phone-os/pull/36) |
| D8 | The calculator works on the glass. | | NOT_RUN | [PR #30](https://github.com/louiscalata/old-phone-os/pull/30) |
| D9 | A camera still, and the drain while it is taken. | | NOT_RUN | [PR #32](https://github.com/louiscalata/old-phone-os/pull/32) |
| D10 | Folded posture, and bedside on the real hinge. | | NOT_RUN | [PR #21](https://github.com/louiscalata/old-phone-os/pull/21) |
| D11 | The apps index and More apps on the glass. | | NOT_RUN | [PR #23](https://github.com/louiscalata/old-phone-os/pull/23) |
| D12 | Hinge angle: the postures closed, book, flat, tent and back, and back mode with the lit screen following the side that faces you. | | NOT_RUN | no pull request number yet; the November 15 report is in the paragraph below |

D12 is a partial record, not a pass. As reported by the PC session, on November 15, 2026, on one Surface Duo with the
hinge code running as an installed release, the owner folded the phone back and saw the one-screen layout, taps, the
lit screen switching about one second after a flip, and both screens lighting after the lid opened; the shell's log
showed all five postures. **NOT_RUN**: a dark screen ignoring touch, a cold boot with `opos-sensorfwd-delayed.timer`, ten cold
boots, and the Settings Hinge line on the glass. The row keeps Date empty and Result NOT_RUN until a dated run with an
evidence link fills both.

## Next

Linux CI portability fixes were verified on a Debian VM. On November 10,
2026, the [hosted Ubuntu baseline](https://github.com/louiscalata/old-phone-os/pull/103)
passed the Python 3.11/3.13 matrix: each version discovered 4,880 tests with
43 explicit skips and zero failures. This does not establish a pass for later
source changes or for the skipped checks.

The combined runtime work was merged through [PR #104](https://github.com/louiscalata/old-phone-os/pull/104).
The [tests workflow](https://github.com/louiscalata/old-phone-os/actions/runs/43296984042)
passed for `f2cd1c9fc64be9d9f5108544633be18b038f4964` on November 12, 2026.
That workflow runs unittest discovery on Ubuntu with Python 3.11 and 3.13; it does
not run the optional repository guard. Its result is separate from local macOS checks.
Earlier local candidate results are historical. This CI result does not establish
phone behavior or a browser pass for these documentation edits; the device checks
above remain **NOT_RUN**.

### Historical local candidate checks — November 10, 2026

Before the merge through PR #104, the combined runtime candidate reported 255
focused local tests: 253 passed and two Linux-specific fixture checks failed on
Mac, with no skips. Eight actual-script Notes cases passed. Its served page with
all switches measured 101,868 bytes against the 102,000-byte gate. These counts
and the byte measurement describe that earlier candidate, not the current tree.

### Remaining work

1. **Battery life on a real phone.** Run a Duo route (the OS image or Android with Termux) through
   the same daily routine as the stock system and record battery life; no such measurement exists.
2. **Real calls and texts.** Verify opt-in oFono dialing and outgoing SMS on a phone with a working modem.
   Connect incoming calls and texts to Phone and Messages.
3. **On-phone answers.** Measure Llama 3.2 3B, and 1B over more than one session, on an old phone
   and pick the default from the measurement, not a guess.
4. **Connectors.** Plug chat services into Messages as connectors (one unified inbox), never as
   separate apps.
5. **Internet sandbox.** Run the browser and social apps in a sandbox the governor can throttle
   or refuse, with a one-line reason.
6. **Setup gaps.** Verify first run's Wi-Fi handoff on the phone. The optional kiosk PIN can be enforced when a PIN is
   saved. The kiosk's first-run screen has no PIN setup step.

Ideas and bug reports are welcome as GitHub issues.
