// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Codex gpt-6.2-sol

use opos_gpu_link::proto;

fn bytes(field: &str) -> Vec<u8> {
    if field == "EMPTY" {
        return Vec::new();
    }
    let pairs = field.as_bytes().chunks_exact(2);
    assert!(pairs.remainder().is_empty());
    pairs
        .map(|pair| {
            let pair = std::str::from_utf8(pair).unwrap();
            u8::from_str_radix(pair, 16).unwrap()
        })
        .collect()
}

fn check_mac(result: Result<String, proto::ProtoError>, expected: &str, line: usize) {
    if expected == "ERR" {
        let error = result.unwrap_err();
        assert_eq!(error.code, "request", "line {line}: expected ERR");
    } else {
        assert_eq!(result.unwrap(), expected, "line {line}");
    }
}

#[test]
fn python_wire_vectors() {
    let kinds = [
        "frame",
        "code",
        "pc_id",
        "unhex",
        "request_mac",
        "reply_mac",
        "same_mac",
        "valid_label",
    ];
    let mut counts = [0; 8];
    for (index, row) in include_str!("vectors.tsv").lines().enumerate() {
        if row.starts_with('#') {
            continue;
        }
        let line = index + 1;
        let fields: Vec<_> = row.split('\t').collect();
        match fields.as_slice() {
            ["frame", input, expected] => {
                let input = bytes(input);
                let expected = bytes(expected);
                assert_eq!(proto::frame(&input), expected, "line {line}");
                assert_eq!(proto::try_frame(&input).unwrap(), expected, "line {line}");
            }
            ["code", label, key, expected] => {
                assert_eq!(
                    proto::code(label, &bytes(key)).unwrap(),
                    *expected,
                    "line {line}"
                );
            }
            ["pc_id", key, expected] => {
                assert_eq!(proto::pc_id(&bytes(key)), *expected, "line {line}");
            }
            ["unhex", value, size, expected] => {
                let expected = (*expected != "NONE").then(|| bytes(expected));
                assert_eq!(
                    proto::unhex(value, size.parse().unwrap()),
                    expected,
                    "line {line}"
                );
            }
            ["request_mac", key, epoch, method, target, range_value, nonce, body, expected] => {
                let result = proto::request_mac(
                    &bytes(key),
                    &bytes(epoch),
                    method,
                    target,
                    range_value,
                    &bytes(nonce),
                    &bytes(body),
                );
                check_mac(result, expected, line);
            }
            ["reply_mac", key, nonce, status, content_range, body, expected] => {
                let body = (*body != "NONE").then(|| bytes(body));
                let result = proto::reply_mac(
                    &bytes(key),
                    &bytes(nonce),
                    status.parse().unwrap(),
                    content_range,
                    body.as_deref(),
                );
                check_mac(result, expected, line);
            }
            ["same_mac", a, b, expected] => {
                assert_eq!(
                    proto::same_mac(a, b),
                    expected.parse::<bool>().unwrap(),
                    "line {line}"
                );
            }
            ["valid_label", label, expected] => {
                assert_eq!(
                    proto::valid_label(label),
                    expected.parse::<bool>().unwrap(),
                    "line {line}"
                );
            }
            _ => panic!("line {line}: invalid vector row {row:?}"),
        }
        let kind_index = kinds.iter().position(|kind| *kind == fields[0]).unwrap();
        counts[kind_index] += 1;
    }
    for (kind, count) in kinds.into_iter().zip(counts) {
        assert!(count > 0, "no vectors checked for {kind}");
    }
}
