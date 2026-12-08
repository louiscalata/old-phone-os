# opos-linkd packaging

The opos-linkd service runs under systemd as a child of PID 1. It is never
deployed as an Android service because OPOS has no Android runtime.

## Install layout

- Daemon: `/usr/lib/opos/opos-linkd` (mode 0755)
- Client: `/usr/lib/opos/opos-linkctl` (mode 0755)
- Client symlink: `/usr/bin/opos-linkctl -> /usr/lib/opos/opos-linkctl`
- Unit file: `/usr/lib/systemd/system/opos-linkd.service`
- System user definitions: `/usr/lib/sysusers.d/opos-linkd.conf`
- Runtime socket: `/run/opos-linkd/history.sock` (0660, `opos-linkd:opos-ui`)
- Runtime directory: `/run/opos-linkd` (0750, `opos-linkd:opos-ui`)
- History log: `/var/lib/opos-linkd/history/history.log` (0600)
- Config: `/etc/opos/linkd.env` (required), one line:
  `OPOS_LINKD_LISTEN=<loopback-ip>:<port>`

## Configuration

The unit carries no default listen address. The daemon refuses to start
without `--listen` and refuses any address that is not loopback, so the
configured value must be a numeric loopback address and port, for example `127.0.0.1:<port>` or `[::1]:<port>`.

The daemon's `--history-socket PATH` overrides its default
`$RUNTIME_DIRECTORY/history.sock`, or `/run/opos-linkd/history.sock` when that
environment variable is absent. The client defaults to
`/run/opos-linkd/history.sock`; `OPOS_LINKD_HISTORY_SOCKET` overrides that,
and `opos-linkctl --socket PATH history stats` overrides the client environment.

## Enabling the service

Install the sysusers file and create its system account/group with the target's
systemd-sysusers integration before starting the unit. The account has no
password and uses `/usr/sbin/nologin`; it has primary group `opos-ui`.
Enable the unit during the image build with:

```
systemctl enable opos-linkd.service
```

No network or device access is needed at build time.

## State

Runtime state lives in `/var/lib/opos-linkd`, managed by systemd's
`StateDirectory` directive with mode 0700.
The History store is in its `history` subdirectory (0700). DEFAULT pending
Louis: history is unencrypted at rest on userdata with a 0600 log;
encryption plugs in through `Codec`. DEFAULT pending Louis: startup fails
closed on history open/verification or socket bind errors, before readiness
and before serving `/healthz`. An unreadable or corrupt existing log must be
inspected or removed by an operator; the daemon never automatically deletes
that user data. Incomplete final records are repaired by the store as described
in [the contract](../HISTORY-CONTRACT.md).

## Health check

The health check is an HTTP liveness probe against the configured address:

```
. /etc/opos/linkd.env
curl -fsS "http://${OPOS_LINKD_LISTEN}/healthz"
```

It prints `ok` when the daemon's health handler answers.

## Users

The service runs as the static system user `opos-linkd`, primary group
`opos-ui`. systemd supplies the runtime directory and group ownership;
`UMask=0077` remains in force, and the daemon explicitly sets the socket to
0660. The socket directory must be trusted and only one daemon may own its
socket/store. The protocol adds no caller authentication beyond filesystem
access controls.

OPEN pending Louis: the packaged kiosk/Settings session username is undecided.
The sysusers file contains only a commented membership placeholder. No session
user is added to `opos-ui` by this package. Target caller access remains untested.
D-Bus names are reserved only: D-Bus is not served and no bus policy is shipped.

## Binaries

The aarch64 job is configured to package `opos-linkd` and `opos-linkctl` in the
CI artifact `opos-linkd-aarch64-linux`, with `SHA256SUMS` covering both files.
This describes the workflow configuration, not a measured artifact build.

## Verification status

- NOT_RUN: CI and aarch64 job/artifact verification for this change.
- NOT_RUN: `systemd-analyze`, sysusers creation and a real unit start.
- NOT_RUN: authorised and denied caller tests on a target.
- NOT_RUN: phone/device execution and packaging installation.
- D-Bus not served; bus policy not shipped; D-Bus runtime checks NOT_RUN.

DEFAULT pending Louis: the inference backend is off until a model is installed.
The amendment questions remain OPEN in [HISTORY-CONTRACT.md](../HISTORY-CONTRACT.md).
