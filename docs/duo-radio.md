<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Radio recovery

The network page has two more actions when network control is on.

- Restart Wi-Fi turns the Wi-Fi radio off and then on through NetworkManager. It needs the `enable-disable-wifi` permission.
- Restart modem asks oFono to set `Online` false and then true on `/ril_0` (or `OPOS_OFONO_MODEM`). The reply text is not kept.

`opos-diag` prints three watch lines after the read-only radio block: whether `wlan0` exists, whether oFono's `/ril_0` object responds to a read-only `GetProperties` query, and the state of the unique remoteproc whose NUL-separated device-tree compatible list contains the exact value `qcom,sm8150-adsp-pas`. The oFono query disables service auto-start and suppresses its payload and errors; failures and timeouts are reported as unavailable. Zero or multiple ADSP matches, or an unreadable or unrecognized state, are unavailable. `running` is ONLINE; `offline`, `suspended` and `crashed` are not ONLINE. The raw state text is not printed.

None of this has been run on a phone. **NOT_RUN.**
