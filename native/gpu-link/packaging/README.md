# opos-linkd packaging

The opos-linkd service runs under systemd as a child of PID 1. It is never
deployed as an Android service because OPOS has no Android runtime.

## Install layout

- Binary: `/usr/lib/opos/opos-linkd` (mode 0755)
- Unit file: `/usr/lib/systemd/system/opos-linkd.service`
- Config: `/etc/opos/linkd.env` (required), one line:
  `OPOS_LINKD_LISTEN=<loopback-ip>:<port>`

## Configuration

The unit carries no default listen address. The daemon refuses to start
without `--listen` and refuses any address that is not loopback, so the
configured value must be a numeric loopback address and port, for example `127.0.0.1:<port>` or `[::1]:<port>`.

## Enabling the service

Enable the unit during the image build with:

```
systemctl enable opos-linkd.service
```

No network or device access is needed at build time.

## State

Runtime state lives in `/var/lib/opos-linkd`, managed by systemd's
`StateDirectory` directive with mode 0700.

## Health check

The health check is an HTTP liveness probe against the configured address:

```
. /etc/opos/linkd.env
curl -fsS "http://${OPOS_LINKD_LISTEN}/healthz"
```

It prints `ok` when the daemon's health handler answers.

## Users

The health-only stage uses `DynamicUser=yes`. The later History integration
(D-Bus policy) needs a static `opos-linkd` system user, created by a
`sysusers.d` file before the bus policy is installed.

## Binaries

The aarch64 binary is the `opos-linkd` file in the CI artifact
`opos-linkd-aarch64-linux` (uploaded by the native-gpu-link aarch64 job),
together with its `SHA256SUMS`.
