# GPU Link v1 wire format

Written by Codex gpt-6.2-sol

The Python reference advertises protocol version `1` in its unsigned greeting, a JSON object with `proto`, `label`, and lowercase-hex `epoch`. The label and epoch must pass their respective validation. (gpu_link_proto.py:12, gpu_link_proto.py:362–366)

## Framing, hex, and labels

- Frame a byte string by writing its byte count as an unsigned four-byte big-endian integer followed by the original bytes. An empty value is four zero bytes. The largest representable length is 4,294,967,295 bytes. The conversion raises `OverflowError` if the length exceeds that value (INFERENCE from gpu_link_proto.py:51–53). A protocol error code for frame overflow is not defined by the reference. (gpu_link_proto.py:43–53)
- `unhex(value, size)` accepts a string of exactly twice `size` characters from `0–9` and `a–f`, and returns the decoded bytes. Invalid input returns `None`. For size zero the empty string decodes to empty bytes. (gpu_link_proto.py:31, gpu_link_proto.py:72–76)
- A label is 1–24 characters long. Its first and last characters are ASCII letters or digits. Interior characters may also be ASCII spaces or hyphens. The entire string must match. (gpu_link_proto.py:30, gpu_link_proto.py:56–58)

## Enrolment and PC identity

- Concatenate the frames of ASCII `opos-link-v1-code`, the UTF-8 PC label, and the raw key. Compute SHA-256, interpret the entire digest as an unsigned big-endian integer, reduce modulo 1,000,000, and render six decimal digits with leading zeroes. The derivation helper applies no label or key length validation. The enrolment parser requires a valid label and a 32-byte key encoded as lowercase hex. (gpu_link_proto.py:13, gpu_link_proto.py:16, gpu_link_proto.py:61–64, gpu_link_proto.py:291–298)
- Compute the PC ID by SHA-256 hashing the raw key, taking the first eight digest bytes, and encoding them as 16 lowercase hexadecimal characters. This helper applies no key length validation. (gpu_link_proto.py:20, gpu_link_proto.py:67–69)

## Request MAC

Concatenate one frame per field in the following order. Compute HMAC-SHA-256 with the raw key and emit the full digest as lowercase hex. (gpu_link_proto.py:14, gpu_link_proto.py:97–106)

| Order | Bytes inside the frame |
| --- | --- |
| 1 | ASCII `opos-link-v1` (gpu_link_proto.py:14, gpu_link_proto.py:98) |
| 2 | Raw 16-byte epoch (gpu_link_proto.py:18, gpu_link_proto.py:84–85, gpu_link_proto.py:99) |
| 3 | Exact ASCII method, `GET` or `POST` (gpu_link_proto.py:88–89, gpu_link_proto.py:100) |
| 4 | Exact ASCII target including any query (gpu_link_proto.py:90–91, gpu_link_proto.py:101, gpu_link_proto.py:32) |
| 5 | Exact ASCII range value, which may be empty (gpu_link_proto.py:92–93, gpu_link_proto.py:102) |
| 6 | Raw 12-byte nonce (gpu_link_proto.py:17, gpu_link_proto.py:86–87, gpu_link_proto.py:103) |
| 7 | Raw 32-byte SHA-256 digest of the exact body bytes, including for an empty body (gpu_link_proto.py:94, gpu_link_proto.py:104) |

Invalid method, types, fixed lengths, or non-ASCII target or range raise `request`. The key must be 32 bytes. The MAC helper checks ASCII for the target and range. Separate parsers apply the route and range grammars. (gpu_link_proto.py:16, gpu_link_proto.py:79–106, gpu_link_proto.py:236–274)

- GET targets are `/v1/hello`, `/v1/work?wait=N` with decimal `N` from 0 to 20 without leading zeroes, and `/v1/models/H` with a 64-character lowercase hex digest. POST targets are `/v1/enrol`, `/v1/status`, and `/v1/runs/H/text` with a 32-character lowercase hex run ID. Unsupported method/target pairs raise `request`. (gpu_link_proto.py:32–34, gpu_link_proto.py:236–258)
- A parsed range is `bytes=START-END` with decimal integers without leading zeroes except for zero itself. Endpoints are inclusive and must satisfy `0 <= START <= END < total`. Invalid ranges raise `range`. The formatter emits `bytes START-END/TOTAL` for an already validated range. (gpu_link_proto.py:35, gpu_link_proto.py:261–279)

## Reply MAC

Concatenate one frame per field in the following order. Compute HMAC-SHA-256 with the raw 32-byte key and emit the full digest as lowercase hex. (gpu_link_proto.py:15–16, gpu_link_proto.py:109–132)

| Order | Bytes inside the frame |
| --- | --- |
| 1 | ASCII `opos-link-v1-reply` (gpu_link_proto.py:15, gpu_link_proto.py:126) |
| 2 | Raw 12-byte request nonce (gpu_link_proto.py:17, gpu_link_proto.py:114–115, gpu_link_proto.py:127) |
| 3 | ASCII decimal integer status between 100 and 599 inclusive (gpu_link_proto.py:116–117, gpu_link_proto.py:128) |
| 4 | Exact ASCII Content-Range value, or an empty string (gpu_link_proto.py:118–122, gpu_link_proto.py:129) |
| 5 | Empty bytes for a missing body, otherwise the raw SHA-256 digest of the body bytes (gpu_link_proto.py:130) |

A missing body is allowed for 200 with an empty Content-Range or for 206 with a nonempty Content-Range. A present body always requires an empty Content-Range. An empty present body contributes a frame containing 32 digest bytes. A missing body contributes a zero-length frame. The helper checks the Content-Range's ASCII encoding and emptiness, and validation failures raise `request`. (gpu_link_proto.py:109–132)

## MAC comparison

Both operands must decode as 32 bytes of lowercase hex. Invalid operands return false. For valid operands, `hmac.compare_digest` compares the original ASCII strings in constant time. (gpu_link_proto.py:72–76, gpu_link_proto.py:135–139)

## Constants, limits, and errors

| Item | Value and application |
| --- | --- |
| Protocol version | 1 (gpu_link_proto.py:12, gpu_link_proto.py:366) |
| Key / nonce / epoch / lease / PC ID | 32 / 12 / 16 / 16 / 8 bytes (gpu_link_proto.py:16–20) |
| Enrolment / status / text request bodies | 1,024 / 2,048 / 8,192 raw bytes respectively (gpu_link_proto.py:21–23, gpu_link_proto.py:291–294, gpu_link_proto.py:312–315, gpu_link_proto.py:342–345) |
| Work reply | 65,536 raw bytes (gpu_link_proto.py:24, gpu_link_proto.py:395–398) |
| Question / partial answer in work reply | 4,096 / 12,288 UTF-8 bytes respectively. The answer limit also caps text-post offsets and acknowledged byte counts and the reported stored count. (gpu_link_proto.py:25–26, gpu_link_proto.py:346–352, gpu_link_proto.py:386–398, gpu_link_proto.py:401–412) |
| Whole numbers | 0 through 9,007,199,254,740,991 inclusive (gpu_link_proto.py:27, gpu_link_proto.py:159–161, gpu_link_proto.py:194–197, gpu_link_proto.py:287–288) |
| Nonces per PC | Constant 4,096. Nonce retention and replay handling are not defined by the reference. (gpu_link_proto.py:28, gpu_link_proto.py:79–106) |

- JSON encoding uses compact UTF-8 with literal non-ASCII characters. Decoding requires an object, allows at most four nested containers including the root, and rejects duplicate keys, nonfinite numbers, and integers outside the whole-number rule. Decimal tokens use one to six whole digits without leading zeroes except zero itself, a dot, and one to three fractional digits, with a value at most 100,000. (gpu_link_proto.py:37–38, gpu_link_proto.py:142–169, gpu_link_proto.py:172–233)
- Error bodies are JSON objects with the single `error` field. Accepted codes are `lease`, `state`, `text`, `too_long`, `rate`, `range`, `model`, and `request`. `ProtoError.code` carries the code. This module raises `request` for malformed messages, `range` for range parser failures, `too_long` for exceeded body or work-text limits, and `text` for disallowed controls in emitted text or UTF-8 encoding failures in validated text. The trigger conditions for `lease`, `state`, `rate`, and `model`, and the general HTTP status mapping of wire errors, are not defined by the reference. (gpu_link_proto.py:40–48, gpu_link_proto.py:142–169, gpu_link_proto.py:200–205, gpu_link_proto.py:261–274, gpu_link_proto.py:342–359, gpu_link_proto.py:386–398, gpu_link_proto.py:415–419)

## Provenance and scope

`tests/gen_vectors.py` computes every vector from the Python reference module `src/opos/gpu_link_proto.py` of this repository (protocol 1, 419 lines) and writes `tests/vectors.tsv`. `python3 tests/gen_vectors.py --check` regenerates the vectors in memory and exits 1 on any difference; the CI `test` job runs it. `tests/vectors.rs` checks every row against the Rust helpers in `src/proto.rs`.

The Rust crate names protocol 2 (`PROTO = 2`) and keeps `LEGACY_PROTO = 1`. The reference in this repository implements protocol 1.

Measured on 2026-12-05 by an AST comparison against a checkout of the opos-gpu-link project (not reproducible from this repository alone): the eight helper functions the vectors cover (`frame`, `valid_label`, `code`, `pc_id`, `unhex`, `request_mac`, `reply_mac`, `same_mac`) are identical in this repository's 419-line module and in the 494-line protocol 2 module of the opos-gpu-link project (its phone-service and companion copies are the same file; last changed at commit 3afd5b76). So the vectors apply to both versions of those helpers.

The Rust `code` returns a `request` error for an invalid label or a key that is not 32 bytes; the reference derives a code for any input and leaves that check to the caller (gpu_link_proto.py:61-64).

Not covered by the vectors: frames above 4,294,967,295 bytes, extreme hex sizes, invalid enrolment-code arguments, the JSON, route, range, enrolment, status and text parsers, the reply encoders, replay protection, timing behaviour, and everything that protocol 2 added.

The unit test in `src/proto.rs` that signs the target `/v1/lanes/g1/status` uses a target that the protocol 1 route parser does not accept for status (it accepts `/v1/status`; gpu_link_proto.py:236-258). The MAC helpers sign any ASCII target, so the vectors do not depend on it.
