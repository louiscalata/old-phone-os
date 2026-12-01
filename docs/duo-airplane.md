<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Airplane mode

`src/opos/airplane.py` plans an airplane change for `phy0` and `hci0` only. Other rfkill entries are left as they are. A radio is blocked or restored only when its soft-block state was read as `no`; missing or malformed state is left untouched. When the prior oFono `Online` value is known, the plan sets it false and a later restore returns it to that value. If that value is unknown, the modem is left untouched.

Forget and Wi-Fi off return a confirmation sentence when Wi-Fi is connected and neither USB nor mobile data is up.

The network page does not call this yet. Not measured on a phone. **NOT_RUN.**
