// SPDX-License-Identifier: GPL-3.0-or-later
//! Byte framing, signatures and labels for the GPU Link wire protocol.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::fmt;
use subtle::ConstantTimeEq;

pub const LEGACY_PROTO: u32 = 1;
pub const PROTO: u32 = 2;
pub const CODE_PREFIX: &[u8] = b"opos-link-v1-code";
pub const REQUEST_PREFIX: &[u8] = b"opos-link-v1";
pub const REPLY_PREFIX: &[u8] = b"opos-link-v1-reply";
pub const KEY_BYTES: usize = 32;
pub const NONCE_BYTES: usize = 12;
pub const EPOCH_BYTES: usize = 16;
pub const LEASE_BYTES: usize = 16;
pub const PC_ID_BYTES: usize = 8;
pub const MAX_QUESTION_BYTES: usize = 4096;
pub const MAX_ANSWER_BYTES: usize = 12288;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtoError {
    pub code: &'static str,
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code)
    }
}

impl std::error::Error for ProtoError {}

/// Prefixes `value` with its length as a big-endian `u32`.
///
/// # Panics
///
/// Panics if `value` is longer than `u32::MAX` bytes (4 GiB); use
/// [`try_frame`] to handle that case instead.
pub fn frame(value: &[u8]) -> Vec<u8> {
    try_frame(value).expect("value longer than u32::MAX bytes")
}

/// Like [`frame`], but reports an error instead of panicking when `value`
/// does not fit in the 4-byte length prefix.
pub fn try_frame(value: &[u8]) -> Result<Vec<u8>, ProtoError> {
    let len = u32::try_from(value.len()).map_err(|_| ProtoError { code: "request" })?;
    let mut out = Vec::with_capacity(4 + value.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(value);
    Ok(out)
}

pub fn valid_label(label: &str) -> bool {
    let chars: Vec<char> = label.chars().collect();
    let len = chars.len();
    if !(1..=24).contains(&len) {
        return false;
    }
    for (i, &c) in chars.iter().enumerate() {
        let ok = c.is_ascii_alphanumeric() || c == ' ' || c == '-';
        if !ok {
            return false;
        }
        if (i == 0 || i == len - 1) && !c.is_ascii_alphanumeric() {
            return false;
        }
    }
    true
}

pub fn code(pc_label: &str, key: &[u8]) -> Result<String, ProtoError> {
    if !valid_label(pc_label) || key.len() != KEY_BYTES {
        return Err(ProtoError { code: "request" });
    }
    let mut hasher = Sha256::new();
    hasher.update(&try_frame(CODE_PREFIX)?);
    hasher.update(&try_frame(pc_label.as_bytes())?);
    hasher.update(&try_frame(key)?);
    let digest = hasher.finalize();
    let mut r: u64 = 0;
    for &b in digest.as_slice() {
        r = (r * 256 + b as u64) % 1_000_000;
    }
    Ok(format!("{:06}", r))
}

pub fn pc_id(key: &[u8]) -> String {
    let digest = Sha256::digest(key);
    to_hex(&digest[..PC_ID_BYTES])
}

fn nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

pub fn unhex(value: &str, size: usize) -> Option<Vec<u8>> {
    let expected = size.checked_mul(2)?;
    if value.len() != expected {
        return None;
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(size);
    let mut i = 0;
    while i < bytes.len() {
        let hi = nibble(bytes[i])?;
        let lo = nibble(bytes[i + 1])?;
        out.push(hi * 16 + lo);
        i += 2;
    }
    Some(out)
}

pub fn request_mac(
    key: &[u8],
    epoch: &[u8],
    method: &str,
    target: &str,
    range_value: &str,
    nonce: &[u8],
    body: &[u8],
) -> Result<String, ProtoError> {
    if key.len() != KEY_BYTES || epoch.len() != EPOCH_BYTES || nonce.len() != NONCE_BYTES {
        return Err(ProtoError { code: "request" });
    }
    if method != "GET" && method != "POST" {
        return Err(ProtoError { code: "request" });
    }
    if !target.is_ascii() || !range_value.is_ascii() {
        return Err(ProtoError { code: "request" });
    }
    let body_hash = Sha256::digest(body);
    let mut mac =
        Hmac::<Sha256>::new_from_slice(key).map_err(|_| ProtoError { code: "request" })?;
    mac.update(&try_frame(REQUEST_PREFIX)?);
    mac.update(&try_frame(epoch)?);
    mac.update(&try_frame(method.as_bytes())?);
    mac.update(&try_frame(target.as_bytes())?);
    mac.update(&try_frame(range_value.as_bytes())?);
    mac.update(&try_frame(nonce)?);
    mac.update(&try_frame(body_hash.as_slice())?);
    Ok(to_hex(&mac.finalize().into_bytes()))
}

pub fn reply_mac(
    key: &[u8],
    nonce: &[u8],
    status: u16,
    content_range: &str,
    body: Option<&[u8]>,
) -> Result<String, ProtoError> {
    if key.len() != KEY_BYTES || nonce.len() != NONCE_BYTES {
        return Err(ProtoError { code: "request" });
    }
    if !(100..=599).contains(&status) {
        return Err(ProtoError { code: "request" });
    }
    if !content_range.is_ascii() {
        return Err(ProtoError { code: "request" });
    }
    match body {
        None => {
            if !((status == 200 && content_range.is_empty())
                || (status == 206 && !content_range.is_empty()))
            {
                return Err(ProtoError { code: "request" });
            }
        }
        Some(_) => {
            if !content_range.is_empty() {
                return Err(ProtoError { code: "request" });
            }
        }
    }
    let body_hash = match body {
        Some(b) => Sha256::digest(b).to_vec(),
        None => Vec::new(),
    };
    let status_str = status.to_string();
    let mut mac =
        Hmac::<Sha256>::new_from_slice(key).map_err(|_| ProtoError { code: "request" })?;
    mac.update(&try_frame(REPLY_PREFIX)?);
    mac.update(&try_frame(nonce)?);
    mac.update(&try_frame(status_str.as_bytes())?);
    mac.update(&try_frame(content_range.as_bytes())?);
    mac.update(&try_frame(&body_hash)?);
    Ok(to_hex(&mac.finalize().into_bytes()))
}

pub fn same_mac(a: &str, b: &str) -> bool {
    let ba = match unhex(a, KEY_BYTES) {
        Some(v) => v,
        None => return false,
    };
    let bb = match unhex(b, KEY_BYTES) {
        Some(v) => v,
        None => return false,
    };
    if ba.len() != bb.len() {
        return false;
    }
    ba.ct_eq(&bb).into()
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX_CHARS: &[u8] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX_CHARS[(b >> 4) as usize] as char);
        s.push(HEX_CHARS[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> Vec<u8> {
        (0..32u8).collect()
    }
    fn test_epoch() -> Vec<u8> {
        (0..16u8).collect()
    }
    fn test_nonce() -> Vec<u8> {
        (0..12u8).collect()
    }

    #[test]
    fn test_frame() {
        assert_eq!(frame(b"abc"), vec![0, 0, 0, 3, 97, 98, 99]);
    }

    #[test]
    fn test_try_frame() {
        assert_eq!(try_frame(b""), Ok(vec![0, 0, 0, 0]));
        assert_eq!(try_frame(b"ab"), Ok(vec![0, 0, 0, 2, b'a', b'b']));
    }

    #[test]
    fn test_code() {
        let key = test_key();
        assert_eq!(code("Louis PC", &key).unwrap(), "396929");
    }

    #[test]
    fn test_code_bad_inputs() {
        let key = test_key();
        assert!(code("", &key).is_err());
        assert!(code(" a", &key).is_err());
        assert!(code("a ", &key).is_err());
        assert!(code(&"x".repeat(25), &key).is_err());
        assert!(code("é", &key).is_err());
        assert!(code("Louis PC", &key[..31]).is_err());
        let mut too_long = key.clone();
        too_long.push(0);
        assert_eq!(too_long.len(), 33);
        assert!(code("Louis PC", &too_long).is_err());
        assert!(code(&"x".repeat(24), &key).is_ok());
    }

    #[test]
    fn test_pc_id() {
        let key = test_key();
        assert_eq!(pc_id(&key), "630dcd2966c43366");
    }

    #[test]
    fn test_request_mac_get() {
        let key = test_key();
        let epoch = test_epoch();
        let nonce = test_nonce();
        let result = request_mac(&key, &epoch, "GET", "/v1/work?wait=5", "", &nonce, b"");
        assert_eq!(
            result.unwrap(),
            "721a21bc516e4d3a506f8fcae9bcf2923639009c8dc2a8057180f74b060d6c61"
        );
    }

    #[test]
    fn test_request_mac_post() {
        let key = test_key();
        let epoch = test_epoch();
        let nonce = test_nonce();
        let result = request_mac(
            &key,
            &epoch,
            "POST",
            "/v1/lanes/g1/status",
            "bytes=0-9",
            &nonce,
            b"{\"a\":1}",
        );
        assert_eq!(
            result.unwrap(),
            "4f7d66aedb48cae2463ff3ccfbf17a78ba6346eec42ba20b1c1490ef2c9f6b70"
        );
    }

    #[test]
    fn test_reply_mac_200() {
        let key = test_key();
        let nonce = test_nonce();
        let result = reply_mac(&key, &nonce, 200, "", Some(b"ok"));
        assert_eq!(
            result.unwrap(),
            "d476afa73d9c5db3eb54126b27602fa9a13ca11aa407b1c9aabe20881855d189"
        );
    }

    #[test]
    fn test_reply_mac_206() {
        let key = test_key();
        let nonce = test_nonce();
        let result = reply_mac(&key, &nonce, 206, "bytes 0-9/100", None);
        assert_eq!(
            result.unwrap(),
            "bd1a16b853a22f997156742d48db0ebdd859ee1dfc509a77d35a3d6af62014be"
        );
    }

    #[test]
    fn test_valid_label() {
        assert!(valid_label("A"));
        assert!(valid_label("Louis PC"));
        assert!(valid_label("ok-1 2"));
        assert!(!valid_label("-bad"));
        assert!(!valid_label(""));
        assert!(!valid_label(&"x".repeat(25)));
    }

    #[test]
    fn test_unhex() {
        assert_eq!(unhex("0aff", 2), Some(vec![10, 255]));
        assert_eq!(unhex("0AFF", 2), None);
        assert_eq!(
            unhex("abcdef0123456789", 8),
            Some(vec![0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89])
        );
        assert_eq!(unhex("0g", 1), None);
    }

    #[test]
    fn test_unhex_rejects_non_lowercase_hex() {
        assert_eq!(unhex("AB", 1), None);
        assert_eq!(unhex("0W", 1), None);
        assert_eq!(unhex("0X", 1), None);
        assert_eq!(unhex("0`", 1), None);
        assert_eq!(unhex("0g", 1), None);
    }

    #[test]
    fn test_unhex_rejects_bad_lengths() {
        assert_eq!(unhex("0a", 2), None);
        assert_eq!(unhex("0a0", 1), None);
        assert_eq!(unhex("é0", 1), None);
        assert_eq!(unhex("0000", 1), None);
    }

    #[test]
    fn test_unhex_edge_cases() {
        assert_eq!(unhex("", 0), Some(vec![]));
        assert_eq!(unhex("00", usize::MAX), None);
    }

    #[test]
    fn test_request_mac_bad_method() {
        let key = test_key();
        let epoch = test_epoch();
        let nonce = test_nonce();
        let result = request_mac(&key, &epoch, "PUT", "/v1/work", "", &nonce, b"");
        assert!(result.is_err());
    }

    #[test]
    fn test_reply_mac_bad_range() {
        let key = test_key();
        let nonce = test_nonce();
        let result = reply_mac(&key, &nonce, 200, "bytes 0-1/2", Some(b""));
        assert!(result.is_err());
    }

    #[test]
    fn test_same_mac() {
        let x = "ab".repeat(32);
        assert!(same_mac(&x, &x));
        let upper = "AB".repeat(32);
        assert!(!same_mac(&x, &upper));
    }

    #[test]
    fn test_same_mac_variants() {
        let x = "ab".repeat(32);
        let y = "cd".repeat(32);
        assert!(same_mac(&x, &x));
        assert!(!same_mac(&x, &y));
        assert!(!same_mac(&x, &"AB".repeat(32)));
        assert!(!same_mac(&x, "ab".repeat(31).as_str()));
        assert!(!same_mac(&x, &"zz".repeat(32)));
    }
}
