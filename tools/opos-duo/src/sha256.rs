// SPDX-License-Identifier: GPL-3.0-or-later

//! Streaming SHA-256 (FIPS 180-4), std only.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

const BLOCK_LEN: usize = 64;
const STREAM_BUF: usize = 1024 * 1024;

/// Streaming SHA-256 state.
#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    buffer: [u8; BLOCK_LEN],
    buffered: usize,
    total_len: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    /// New hasher with the FIPS 180-4 initial values.
    pub fn new() -> Self {
        Sha256 {
            state: H0,
            buffer: [0u8; BLOCK_LEN],
            buffered: 0,
            total_len: 0,
        }
    }

    /// Absorb more bytes; may be called any number of times with any chunk sizes.
    pub fn update(&mut self, data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        let mut offset = 0usize;
        if self.buffered > 0 {
            let need = BLOCK_LEN - self.buffered;
            let take = if data.len() < need { data.len() } else { need };
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            offset = take;
            if self.buffered == BLOCK_LEN {
                let block = self.buffer;
                compress(&mut self.state, &block);
                self.buffered = 0;
            }
        }
        while data.len() - offset >= BLOCK_LEN {
            let mut block = [0u8; BLOCK_LEN];
            block.copy_from_slice(&data[offset..offset + BLOCK_LEN]);
            compress(&mut self.state, &block);
            offset += BLOCK_LEN;
        }
        let rest = data.len() - offset;
        if rest > 0 {
            self.buffer[..rest].copy_from_slice(&data[offset..]);
            self.buffered = rest;
        }
    }

    /// Consume the hasher and return the 32-byte digest.
    pub fn finalize(self) -> [u8; 32] {
        Self::finalize_with(self, 0x80)
    }

    /// Same as `finalize`, but appends the given padding byte (0x80 for SHA-256).
    fn finalize_with(self, pad_byte: u8) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        let mut msg = Vec::with_capacity(self.buffered + 1 + 8);
        msg.extend_from_slice(&self.buffer[..self.buffered]);
        msg.push(pad_byte);
        while msg.len() % BLOCK_LEN != 56 {
            msg.push(0u8);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());

        let mut state = self.state;
        let mut offset = 0usize;
        while offset < msg.len() {
            let end = if msg.len() - offset < BLOCK_LEN {
                msg.len()
            } else {
                offset + BLOCK_LEN
            };
            let mut block = [0u8; BLOCK_LEN];
            block[..end - offset].copy_from_slice(&msg[offset..end]);
            compress(&mut state, &block);
            offset = end;
        }

        let mut out = [0u8; 32];
        for (i, word) in state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

fn compress(state: &mut [u32; 8], block: &[u8; BLOCK_LEN]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            block[i * 4],
            block[i * 4 + 1],
            block[i * 4 + 2],
            block[i * 4 + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];

    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// Lowercase hex encoding.
pub fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Digest of an in-memory buffer as lowercase hex.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    to_hex(&hasher.finalize())
}

/// Digest of a whole reader, using a 1 MiB buffer. Returns (hex digest, bytes read).
pub fn sha256_reader<R: std::io::Read>(r: &mut R) -> std::io::Result<(String, u64)> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_BUF];
    let mut total = 0u64;
    loop {
        let read = r.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total += read as u64;
    }
    Ok((to_hex(&hasher.finalize()), total))
}

/// Digest of a file, using a 1 MiB buffer. Returns (hex digest, bytes read).
pub fn sha256_file(path: &std::path::Path) -> std::io::Result<(String, u64)> {
    let mut file = std::fs::File::open(path)?;
    sha256_reader(&mut file)
}

#[cfg(test)]
mod tests {
    use super::{sha256_file, sha256_hex, sha256_reader, to_hex, Sha256};
    use std::io::Cursor;
    use std::path::PathBuf;

    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const ABC448: &str = "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
    const MILLION_A: &str = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";

    fn temp_dir(tag: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "opos-duo-sha256-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        path
    }

    fn chunked_digest(data: &[u8], size: usize) -> String {
        let mut hasher = Sha256::new();
        let mut offset = 0usize;
        while offset < data.len() {
            let end = if data.len() - offset < size {
                data.len()
            } else {
                offset + size
            };
            hasher.update(&data[offset..end]);
            offset = end;
        }
        to_hex(&hasher.finalize())
    }

    fn byte_at_a_time(data: &[u8]) -> String {
        let mut hasher = Sha256::new();
        for byte in data {
            hasher.update(&[*byte]);
        }
        to_hex(&hasher.finalize())
    }

    #[test]
    fn empty_input() {
        assert_eq!(sha256_hex(b""), EMPTY);
        assert_eq!(byte_at_a_time(b""), EMPTY);
    }

    #[test]
    fn abc_input() {
        assert_eq!(sha256_hex(b"abc"), ABC);
        assert_eq!(byte_at_a_time(b"abc"), ABC);
    }

    #[test]
    fn fifty_six_byte_input() {
        let data = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(data.len(), 56);
        assert_eq!(sha256_hex(data), ABC448);
        assert_eq!(byte_at_a_time(data), ABC448);
    }

    #[test]
    fn one_million_a() {
        let mut hasher = Sha256::new();
        let chunk = [b'a'; 1000];
        for _ in 0..1000 {
            hasher.update(&chunk);
        }
        assert_eq!(to_hex(&hasher.finalize()), MILLION_A);
    }

    #[test]
    fn uneven_chunk_sizes_match() {
        let data: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let expected = sha256_hex(&data);
        for size in [1usize, 63, 64, 65, 1000] {
            assert_eq!(chunked_digest(&data, size), expected, "chunk size {}", size);
        }
        assert_eq!(byte_at_a_time(&data), expected);
    }

    #[test]
    fn default_matches_new() {
        let mut a = Sha256::default();
        a.update(b"abc");
        let mut b = Sha256::new();
        b.update(b"abc");
        assert_eq!(to_hex(&a.finalize()), to_hex(&b.finalize()));
    }

    #[test]
    fn to_hex_is_lowercase_and_padded() {
        assert_eq!(to_hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
    }

    #[test]
    fn reader_matches_buffer_digest() {
        let data = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let mut cursor = Cursor::new(data.as_slice());
        let (hex, len) = sha256_reader(&mut cursor).expect("read");
        assert_eq!(hex, ABC448);
        assert_eq!(len, data.len() as u64);
    }

    #[test]
    fn file_matches_buffer_digest() {
        let dir = temp_dir("file");
        let path = dir.join("payload.bin");
        let data: Vec<u8> = (0..4096u32).map(|i| (i * 7 % 256) as u8).collect();
        std::fs::write(&path, &data).expect("write temp file");

        let (hex, len) = sha256_file(&path).expect("hash temp file");
        assert_eq!(hex, sha256_hex(&data));
        assert_eq!(len, data.len() as u64);

        std::fs::remove_dir_all(&dir).expect("cleanup temp dir");
    }

    #[test]
    fn missing_file_is_an_error() {
        let dir = temp_dir("missing");
        let path = dir.join("absent.bin");
        assert!(sha256_file(&path).is_err());
        std::fs::remove_dir_all(&dir).expect("cleanup temp dir");
    }
}
