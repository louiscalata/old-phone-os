# opos-linkd packaging

The opos-linkd service runs under systemd as a child of PID 1. It is never
deployed as an Android service because OPOS has no Android runtime.

## Install layout

- Binary: `/usr/lib/opos/opos-linkd` (mode 0755)
- Unit file: `/usr/lib/systemd/system/opos-linkd.service`
- Optional config: `/etc/opos/linkd.env` containing
  `OPOS_LINKD_LISTEN=<address:port>` for the USB-C gadget interface.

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

Verify the service is running:

```
curl -fsS http://127.0.0.1:8767/healthz
```

This prints `ok` when the daemon is healthy.

## Binaries

aarch64 binaries are produced by the native-gpu-link CI aarch64 job.