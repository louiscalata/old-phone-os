# OPOS Settings v1 host prototype

This workspace uses Rust 2021 and the standard library only. All crates are GPL-3.0-or-later.

| Crate | Role |
| --- | --- |
| opos-settings-core | Screens, assumed entry placement, brightness, battery, network models and view models |
| opos-sysfs | Injected-root reads, brightness and optional modem-off plans, explicit plan executor |
| opos-nm | nmcli read adapter, permission-gated command plans, fake runner |
| opos-image | os-release and format-1 image identity parsing with a small JSON reader |
| opos-settings | Swappable Ui trait, TextUi and read-only command-line binary |

From `rust/`:

```sh
cargo test --workspace --offline
cargo run --offline -p opos-settings -- --root crates/opos-settings/tests/fixtures/tree --screen display
```

The binary defaults to root `/` and screen `status`. Screens are network, display,
power, status, about and updates. An injected root disables host nmcli reads.
On `/`, network reads use nmcli with selected fields and no rescan. No changes
are executed by the binary. Brightness level 128 and optional modem-off plans
are printed as `would write`. Join plans use nmcli `--ask` with the password
on stdin; this interaction is host-modeled only and is not executed in tests. The sysfs executor is only called by temporary-tree
tests; it rejects canonical paths outside the injected root. Its root must be
trusted and free of concurrent mutation. It does not claim race-proof confinement.

Battery aggregation follows the Python oracle: sum charge_now / sum charge_full
for valid now/full pairs with positive full capacity. No valid pairs means unavailable.
Gauge selection uses only bq27742 entries when any are present, as on the Duo.
With no bq27742 entries, Settings uses entries typed Battery, including in the
static fixture tree.
The expected gauge count is two; an incomplete pair, missing charge_now or zero
charge_full makes the result degraded. Aggregate Full requires both expected gauges
to report Full. Explicit stale=1 fixture markers and unreadable
status also mark gauges stale. There is no universal sysfs age signal: freshness
beyond these indicators is unknown. No gauge is assigned to a physical half.
The design-unit correction follows the Python oracle. Health ratios clamp at one.

Image identity comes from image.json; a missing manifest never invents a version.
Unknown JSON values are parsed and ignored. A BUILD_ID mismatch is a drift finding.
Updates and backup are always unavailable and have no action.

`--screen history` shows the GPU Link history section: entry count, size in bytes
and the oldest entry as raw unix seconds. Settings only calls the `opos-linkctl`
shim (`--linkctl PATH`, default `opos-linkctl` on PATH; an injected root without
`--linkctl` runs no shim). It does not speak D-Bus. The shim contract:
`opos-linkctl history stats` prints exactly `entries=<u64>`, `bytes=<u64>` and
`oldest_unix=<i64, 0 if empty>`, one per line in any order, and exits 0.
`oldest_unix` is the minimum entry timestamp in signed unix seconds, so with
entries present zero and negative values are real timestamps and are shown;
only `entries=0` means "No history".
`opos-linkctl history clear --confirm` exits 0 only once the clear is durable,
2 without `--confirm`, and 1 on a storage error with one line on stderr.
A missing shim shows "History not available". Anything outside the contract
(other keys or lines, bad numbers, `entries=0` with nonzero bytes or oldest, a
nonzero exit such as the shim's exit 1 when the history service is down, more than
4 KiB of output, or no answer within 2 seconds) shows a degraded line, never numbers.
`--clear` alone prints the stats and a confirm prompt, clears nothing and exits 3.
`--clear --confirm` clears after showing the stats, even when the stats are
degraded. Settings exits 0 and prints "Cleared" only on shim exit 0. Shim exit 1
shows the shim's first stderr line and exits 1; a timeout (10 seconds), a signal
or any other exit code shows "Clear status unknown" and exits 1; a missing shim
shows "Not cleared: history not available" and exits 4; shim exit 2 is reported
as an internal bug and exits 70. The shim's stdout during a clear is read and
ignored, whatever its size. The clear call needs a `ClearConfirmed` token that only
the Ui layer can create. Tests use a fake shell script; it also replays output
captured from the real shim (`tests/fixtures/real-linkctl/`).

Not implemented: D-Bus backend (follow-up), a UI toolkit, posture sensing,
installer or backup actions, command-plan execution for networking, idle-policy
control, or telephony. Visual tokens in tokens.rs are placeholders until the
ui-ux-from-scratch lane lands: Source Serif 4 / Inter, #8A8A8A frame, unspecified
modular scale ratio and Dark/Light themes. The Ui trait is the visual seam.
The top-right entry rule is an unconfirmed assumption for Louis;
ENTRY_RULE_CONFIRMED remains false. Unknown, closed and unobserved peek postures
have no entry placement.

All tests use synthetic temporary trees or fake command runners. Brightness and
battery vectors are generated by `python3 rust/oracle/gen_brightness.py` and
`python3 rust/oracle/gen_battery.py` from the checkout root. Both Rust and
`python3 -m unittest tests.test_rust_oracle_vectors` check them. Battery percentages
and unavailable results come from the Python oracle; expected status and degradation
follow the Settings spec, since the Python oracle does not expose completeness.
All on-device checks and device behavior: **NOT_RUN**.
