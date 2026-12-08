<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# History contract

Status: **PROPOSED**, pending review and CI. Written by Codex for Step D.
This document describes the Rust implementation and proposed packaging. It
does not establish a CI, aarch64, systemd or device result.

## CLI contract

Commands:

```text
opos-linkctl [--socket PATH] history stats
opos-linkctl [--socket PATH] history clear --confirm
opos-linkctl --help
opos-linkctl --version
```

Socket precedence: explicit `--socket PATH`, then `OPOS_LINKD_HISTORY_SOCKET`,
then `/run/opos-linkd/history.sock`. `--socket` must precede `history`.

Successful stats print exactly these three LF-terminated stdout lines, in order,
with decimal values substituted for the placeholders:

```text
entries=<u64>
bytes=<u64>
oldest_unix=<i64>
```

An empty store prints exactly:

```text
entries=0
bytes=0
oldest_unix=0
```

`bytes` is the actual encoded log length; MemoryStore uses the equivalent
identity-encoded length. `oldest_unix` is the minimum entry timestamp, in signed
Unix seconds. Per Louis's December 8 decision, empty `oldest_unix` is **0 in
both the CLI and the D-Bus contract**. Check `entries == 0` to distinguish an
empty store from a real timestamp of zero. Amendment 01 still says `-1` and
needs a one-line edit; this change does not make that amendment edit.

Confirmed clear succeeds with no stdout and no stderr, only after the store
reports successful completion. Unconfirmed clear is a usage error and makes
no connection. Help prints exactly this line followed by LF:

```text
Usage: opos-linkctl [--socket PATH] history stats | history clear --confirm | --help | --version
```

Version prints `opos-linkctl 0.1.0` followed by LF for the current crate version.
Both help and version must be standalone options.

Exit codes:

- `0`: success, including help/version; stderr is empty.
- `2`: invalid arguments or missing confirmation; stdout is empty and stderr
  is one line: `opos-linkctl: ` followed by the usage line above and LF.
- `1`: transport, timeout, storage or reply failure; stdout is empty and stderr
  is one diagnostic line beginning `opos-linkctl: ` and ending in LF.

The CLI bounds its request, including socket connect, by five seconds. A
timeout is not proof that a submitted clear did not execute; it is not a
successful durability acknowledgement. Storage errors are sanitized and do
not expose private paths or raw store messages.

## Service contract and line protocol

`HistoryService` owns an `Arc<dyn HistoryStore>`. `stats()` returns `Stats`;
`clear(false)` returns `ConfirmRequired` without touching storage;
`clear(true)` returns the removed count only after successful store clear.
`subscribe()` returns a receiver of `ClearedEvent { cleared: u64, at_unix: i64 }`.
Events are sent only after successful clear, including an empty clear (count
zero). A clear error emits no event, including an error after log replacement.

The Unix socket accepts one LF-terminated UTF-8 command per connection, at most
64 bytes before LF. CRLF, extra whitespace, unknown commands and malformed
requests are rejected. Non-subscriber connections close after one reply.
All lines below end with LF; angle-bracket fields represent decimal values.

| Request | Reply |
| --- | --- |
| `STATS` | `OK entries=<u64> bytes=<u64> oldest_unix=<i64>` |
| `CLEAR 0` | `ERR ConfirmRequired` |
| `CLEAR 1` | `OK cleared=<u64>` after successful store completion |
| `SUBSCRIBE` | `OK subscribed`, then `CLEARED cleared=<u64> at_unix=<i64>` after each successful clear |
| Invalid request | `ERR BadRequest` |
| Storage failure | `ERR Io history storage failure` |

Subscription registers before its acknowledgement and writes that acknowledgement
before queued events. It remains open until peer disconnect, unexpected further
input or I/O failure. There are at most eight active connections, including
subscribers; excess connections close immediately. Request reads have a
five-second deadline; ordinary replies have a separate five-second write
deadline. Subscribers have no request deadline after acknowledgement.

The transport relies on socket/directory permissions, with no extra caller
authentication. `bind` may replace an existing socket but refuses a regular
file, directory or symlink at that path. Use a trusted directory and only one
daemon per socket/store; bind does not arbitrate two live servers.

## D-Bus status

Names are reserved, **not served**:

- Bus name: `os.opos.GpuLink1`
- Object path: `/os/opos/GpuLink1`
- Interface: `os.opos.GpuLink1.History`
- Errors: `os.opos.GpuLink1.Error.ConfirmRequired` and `os.opos.GpuLink1.Error.Io`

A future adapter would call `HistoryService` for stats/clear and forward its
cleared events. Its empty `oldest_unix` contract is 0, as above. No D-Bus crate
or new dependency is allowed for this step. No bus connection, bus-name
ownership, bus policy or target authorization result is provided here.

## Install paths

| Item | Path / attributes |
| --- | --- |
| Daemon | `/usr/lib/opos/opos-linkd`, mode 0755 |
| Client | `/usr/lib/opos/opos-linkctl`, mode 0755 |
| Client symlink | `/usr/bin/opos-linkctl -> /usr/lib/opos/opos-linkctl` |
| Unit | `/usr/lib/systemd/system/opos-linkd.service` |
| System user definitions | `/usr/lib/sysusers.d/opos-linkd.conf` |
| Listen configuration | `/etc/opos/linkd.env`, `OPOS_LINKD_LISTEN=<numeric-loopback-ip>:<port>` |
| Runtime directory | `/run/opos-linkd`, 0750, `opos-linkd:opos-ui` |
| History socket | `/run/opos-linkd/history.sock`, 0660, `opos-linkd:opos-ui` |
| State directory | `/var/lib/opos-linkd`, 0700 |
| History directory | `/var/lib/opos-linkd/history`, 0700 |
| History log | `/var/lib/opos-linkd/history/history.log`, 0600 |

The static system user `opos-linkd` has primary group `opos-ui`, no password,
and a nologin shell. The unit retains its hardening and `UMask=0077`; the daemon
explicitly chmods the socket to 0660. The packaged kiosk/Settings session user
is OPEN and undecided. Only a commented group-membership placeholder is shipped.

`opos-linkd --history-socket PATH` overrides the daemon's default
`$RUNTIME_DIRECTORY/history.sock` when `RUNTIME_DIRECTORY` is set, otherwise
`/run/opos-linkd/history.sock`. `--state-dir DIR` overrides `STATE_DIRECTORY`,
whose fallback is `/var/lib/opos-linkd`. The daemon does not use the client's
`OPOS_LINKD_HISTORY_SOCKET` variable.

## Storage and startup

`HistoryStore` provides append, generation, conditional append, list, stats
and clear. `MemoryStore` keeps entries in process memory; `FileStore` persists
length-prefixed records in `history.log`. Each entry has a signed Unix timestamp,
a kind (Ask, Answer, Note or Rewrite), and UTF-8 text limited to 16,384 bytes.
`Codec` transforms each record payload. `IdentityCodec` performs no encryption.

DEFAULT pending Louis: history is stored unencrypted at rest on userdata with
0600 file permissions and a 0700 history directory; encryption belongs behind
`Codec`. Permissions are not encryption, and logical clear is not a claim of
crypto-erase or physical-media erasure.

Use one store instance per directory, shared through `Arc`. Its mutex serializes
append, reads, stats and clear. Independent instances/processes writing the same
directory are unsupported. Generation starts at zero on each store open and is
an in-process fence, not a persistent counter. `append_at` checks generation
under the same lock as clear; stale work returns false. Oversized text is rejected
even when stale. Plain append is unconditional and does not fence old work.

File clear creates an exclusive private temporary file, syncs it, renames it
over the log and syncs the directory. Generation advances as soon as the clear
replaces the log, **even if directory sync then fails and durability cannot be
confirmed**. In that case clear returns an error and emits no service event,
while stale work remains fenced. Failure before replacement leaves generation
unchanged. Successful MemoryStore clear empties its entries and advances its
generation without making a disk-durability claim.

`FileStore::open` verifies complete records and repairs an incomplete final
length prefix or payload by truncating to the last complete boundary and
syncing the file. A complete invalid record is corruption and causes an error,
without automatic deletion of the existing log. Opening also forces an
existing directory to exactly `0700` and an existing log to exactly `0600`,
including repairing modes such as `0000` or `0400` and any setuid, setgid or
sticky bits, refuses symlinks and non-regular nodes in place of the directory
or the log, and removes a stale `history.log.tmp` left by an interrupted
clear. Before each append a torn tail is truncated to the last complete record
boundary, so new records never land behind a partial one. New logs and clear
temporaries are created at 0600.

After creating its state directory, the daemon opens `<state-dir>/history`
with `IdentityCodec`, builds the shared service, binds the history socket and
starts its serving thread before readiness. DEFAULT pending Louis: fail closed
if history open/verification or bind fails. It exits 1 with one stderr line,
before readiness and before serving `/healthz`. The history-open diagnostic
tells the operator an existing log may be unreadable or corrupt and must be
inspected or removed by an operator. It never automatically deletes that log
to recover from a startup error. The TCP health loop still answers `ok` with LF
on `GET /healthz`; it is a liveness check, not an inference or device proof.

DEFAULT pending Louis: the inference backend is off until a model is installed.
This step does not install or run a model.

## Open Louis questions (amend01q)

These remain unresolved; the DEFAULTs above are not decisions:

- Retention and export policy.
- Encryption key handling and required crypto-erase evidence.
- Approval for a non-Rust engine.
- Supported host OS targets.
- Battery cutoff.
- Model class, licence and downloads.

The kiosk/Settings session username and its group membership also remain OPEN.

## NOT_RUN

- CI for this change and the aarch64 job/artifact, including its two binaries
  and SHA256SUMS verification: NOT_RUN until measured.
- `systemd-analyze`, sysusers creation, package installation and real unit start:
  NOT_RUN.
- Authorised and denied callers under target user/group identities: NOT_RUN.
- D-Bus serving and bus-policy tests: NOT_RUN; no D-Bus adapter/policy shipped.
- Phone/device execution and persistent-kernel startup: NOT_RUN.
- Inference/model execution, battery-cutoff behavior, encryption and crypto-erase
  evidence: NOT_RUN.

Local synthetic Rust tests do not change these statuses. Local gate results are
reported separately by the writer; this proposal does not assert they prove
target behavior.
