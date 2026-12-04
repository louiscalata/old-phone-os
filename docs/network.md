<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Network: Wi-Fi and radio status on the Duo OS

Status, November 7, 2026: **written and tested against fake `nmcli`, `mmcli`, `rfkill`, `ip` and `bluetoothctl` scripts on a
computer; not tested on the phone.** Whether the phone's NetworkManager, ModemManager and polkit behave as the fakes do is what
the live checks below are for. This describes the OPOS OS image for the Surface Duo
([packaging/duo-os/README.md](../packaging/duo-os/README.md)). Over-the-air updates, Wikipedia search and a computer-hosted
helper need a network. The image can join one.

## What the page shows

Settings > Network (a link the server adds to the main page only on the Duo OS) opens `/network`, a separate page, because the
main page is at its size budget. It reads, never raising when a tool is missing or slow (that reads as "unavailable"):

| Line | From |
|---|---|
| Wi-Fi: on, off, blocked, connected to which network, signal, address, whether NetworkManager sees internet | `nmcli` (`general status`, `device status`, `device wifi list`, `device show`) |
| Bluetooth: on, off, blocked, no controller | `rfkill list`, `bluetoothctl show`, and `read_radios` (sysfs) |
| Modem, SIM card | `mmcli -K -m any`: state, operator, technology, signal, SIM present or locked. No IMEI, IMSI, ICCID or number is read into the state |
| Mobile data | NetworkManager's `gsm` connection. The port switches it off while Wi-Fi is connected, and the page says so |
| Airplane mode | every radio blocked in `rfkill`, or switched off in NetworkManager or (when `rfkill` does not list it) off in `bluetoothctl`. A radio whose state was not read keeps the answer at "unknown"; it is never counted as blocked. With NetworkManager not answering and no modem row in `rfkill`, the modem is read through ModemManager: registered, connected, searching or enabled means it is on, and a modem that is there but unread, or in any other state, is such a radio (the summary names "mobile data") |
| USB network | `ip -br addr`: `usb0`, `rndis0`, `ncm0` and the like, and their address |
| Clock | With full network connectivity, `timedatectl show -p NTPSynchronized`: explicit `yes` reports set, explicit `no` reports not synced, and a missing, failed or unreadable reply stays unknown |

`NTPSynchronized=no` does not show whether a synchronization service is running.
The [systemd property reference](https://raw.githubusercontent.com/systemd/systemd/main/man/org.freedesktop.timedate1.xml)
distinguishes the kernel's synchronization flag from whether a network time service is enabled.
OPOS reads that flag; it does not start a service or change the clock.

Calls and texts are **still simulated** in the default image. The Network page reports actual radio status and displays
the simulation notice in every status response. The separate oFono adapter can handle outgoing calls and SMS when
`OPOS_CALLS=1`. See [Calls and messages through oFono](duo-ofono.md).

## What it can change

Scan, join (with a password), connect to a saved network, forget, disconnect, and switch Wi-Fi on or off, all through
NetworkManager as the unprivileged user the server runs as (`droidian`). Nothing here uses `sudo`.

- **Switched on by the install.** Changes work only where `OPOS_NETWORK=1` (the image's `opos-server.service.d/20-opos-network.conf`).
  Anywhere else (the desktop demo) the page only reads, so a demo can never change the Wi-Fi of the computer it runs on.
- **Permission is checked first.** `nmcli general permissions` is read; if NetworkManager would refuse (`no`) or ask an administrator
  (`auth`), the page says so in plain words and does not try. Scanning, joining, forgetting and switching Wi-Fi each need their own
  permissions (`wifi.scan`; `network-control` and `settings.modify.system`; `settings.modify.system`; `enable-disable-wifi`).
- **Passwords.** A password is written to a mode 0600 file and passed as `nmcli connection up ... passwd-file`, then the file is deleted. It is never an argument. `OPOS_NET_TTY=1` opts into `nmcli --ask` on a pseudo terminal instead. Neither path has been verified on the phone.
  The non-terminal path assigns the new profile a UUID and activates that exact UUID, so an older profile with the same name
  cannot be selected by name. [nmcli documents UUID selection](https://networkmanager.dev/docs/api/latest/nmcli.html) for identifying
  profiles unambiguously. The password is not kept, logged or returned by OPOS: NetworkManager stores the
  profile (so it is on the phone, in NetworkManager's connection file) and "Forget" deletes it. It is not part of `/api/state`, so
  the helper never sees it, and no network name, saved or visible, is part of the state the helper reads. A password for a saved
  network replaces the saved entry only after the new one is up: a failed join (a wrong password, no address, the network gone) keeps
  the old entry and deletes only the profile that attempt itself left behind, so a wrong password is not retried forever and a
  right one is not lost. "Forget" and that cleanup look at every saved Wi-Fi profile, not the first few that the page lists, and
  say "gone" or "Nothing was saved" only when they have checked: a saved profile whose network name NetworkManager will not give
  could be an entry for the network being joined, so after a failed join the text then says that OPOS could not read every saved
  network and cannot tell whether this one is saved, as "Forget" does.
- **Limits.** A Wi-Fi password is 8 to 63 characters (or 64 hex digits). Networks that need a user name (802.1X, "company or school")
  and WEP are listed but not joinable. Hidden networks can be joined by typing the name. Names starting with a dash are refused.

The Duo image installs `packaging/duo-os/50-opos-network.rules` only when the build is run with `OPOS_NET_POLKIT=1`. Unset leaves it out.
The rule returns yes only when `subject.user` is `droidian` and `subject.system_unit` is `opos-server.service`, and only for
`enable-disable-wifi`, `network-control`, `settings.modify.system` and `wifi.scan`. An ssh login is not that unit, so it is not granted.
Polkit that does not report `subject.system_unit` is not granted. The actions also let that service connect or disconnect any connection and add, change or delete system connections (mobile data and
VPNs included). Whether a running phone actually grants them is **NOT_RUN**.

**Why the Duo OS image needs it.** On the first checkpoint image (November 8, 2026) joining Wi-Fi was refused. Read in the base
(`item-duo1-20261025-port0.22.1`): polkitd 128-1, which reads `/etc/polkit-1/rules.d` and `/usr/share/polkit-1/rules.d` and runs
rules in duktape (`polkitd` links `libduktape.so.207`, not mozjs), and network-manager 1.56.1, whose policy file `org.freedesktop.NetworkManager.policy` has the four actions the
rule names. For a process with no login session, which is what the OPOS server is, the policy's answer is "ask an administrator" for
`network-control` and `wifi.scan`, "ask an administrator" for `settings.modify.system` and "no" for `enable-disable-wifi`; the base's
own `org.freedesktop.NetworkManager.rules` lets only a local, active session of the `sudo` or `netdev` group change system
connections, and `droidian` has no password to answer with. The rule is plain ES5 (one `polkit.addRule`, `subject.user ==
"droidian"`, `polkit.Result.YES`) and `tests/test_duo_polkit.py` pins its four ids against that policy and against `src/opos/net.py`,
and runs its JavaScript under node where there is one. Not run under polkitd itself on the builder. Any other value than `1`, `0` or
empty for `OPOS_NET_POLKIT` stops the build before it starts (a typo such as `yes` used to build an image without the rule and say
nothing), and `verify-image.sh` fails an image whose rule is not the very bytes of the packaged file, or that polkitd could not read, and with
`OPOS_NET_POLKIT=1` or `0` in its environment requires or forbids the file.

**Who can change Wi-Fi.** The page token is served on `GET /network` like the home page, so any local user or process on the phone
can read it and change Wi-Fi as `droidian`: the accepted posture is a single-user phone, where every local process is the owner's.
The polkit rule is wider than Wi-Fi: it also lets the server activate, modify and delete every NetworkManager connection,
mobile data and VPN profiles included.

## Files and settings

| What | Where |
|---|---|
| status and control, command line (`python3 -m opos.net [status\|scan\|probe]`, `join SSID` with the password on standard input) | `src/opos/net.py` |
| the page, the `net_status`, `net_scan`, `net_join`, `net_forget`, `net_wifi` actions | `src/opos/net_page.py`, a block in `src/opos/web.py` |
| turn control on; the opt-in polkit rule; the boot diagnostics "radios" lines | `OPOS_NETWORK=1`, `OPOS_NET_POLKIT=1` at image build, `packaging/duo-os/opos-diag` |
| tests | `tests/test_net.py` |

The actions follow the existing rules: the page token, a loopback origin, JSON only, and their own rate limits.

## Checking it on the phone

As `droidian` over ssh, on the image's checkout (`/opt/opos/src`):

```sh
python3 -m opos.net probe     # the raw nmcli, rfkill, ip, bluetoothctl, mmcli output, to compare with the parsers
python3 -m opos.net status    # what the page will show
nmcli -t general permissions  # this shell's own result; the rule does not grant an ssh login
```

Whether `opos-server.service` is granted the four actions on a phone is **NOT_RUN**.

Then open Settings > Network on the phone, scan, and join a network. The phone's clock reads 1970 until set, which does not stop
a WPA join but does stop secure websites and updates until the time is set.

## Not covered

No airplane-mode switch, no Bluetooth pairing, no mobile-data switch, no SIM PIN entry, no VPN, no enterprise (802.1X) Wi-Fi, and
no change of the NetworkManager or polkit configuration other than the opt-in rule. Wi-Fi joining in the setup wizard
(`src/opos/setup`) is still record-only. Typing a password uses the image's on-screen keyboard (`OPOS_OSK`, [packaging/duo-os/OSK.md](../packaging/duo-os/OSK.md)): `/network` is served through the same injector as the home page, so the password field gets it; seen in a desktop browser, not on the phone.
