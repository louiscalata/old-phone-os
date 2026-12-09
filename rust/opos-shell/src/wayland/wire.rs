// SPDX-License-Identifier: GPL-3.0-or-later
// Written by claude-mythos-5-2

//! Wayland wire codec.
//!
//! Messages are sequences of native-endian 32-bit words (little-endian on
//! every supported target). Each message starts with a two word header: the
//! target object id, then `(size << 16) | opcode` where `size` is the whole
//! message length in bytes including the header.

use std::fmt;

/// Size of the message header in bytes.
const HEADER_LEN: usize = 8;

/// An error produced while encoding or decoding wire data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireError(pub String);

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "wayland wire error: {}", self.0)
    }
}

impl std::error::Error for WireError {}

/// Builds a single outgoing Wayland request.
pub struct MessageBuilder {
    object: u32,
    opcode: u16,
    body: Vec<u8>,
}

impl MessageBuilder {
    /// Starts a request for `object` with the given `opcode`.
    pub fn new(object: u32, opcode: u16) -> Self {
        MessageBuilder {
            object,
            opcode,
            body: Vec::new(),
        }
    }

    fn pad(&mut self) {
        while self.body.len() % 4 != 0 {
            self.body.push(0);
        }
    }

    /// Appends an unsigned 32-bit argument.
    pub fn uint(mut self, value: u32) -> Self {
        self.body.extend_from_slice(&value.to_ne_bytes());
        self
    }

    /// Appends a signed 32-bit argument.
    pub fn int(mut self, value: i32) -> Self {
        self.body.extend_from_slice(&value.to_ne_bytes());
        self
    }

    /// Appends a fixed-point argument given as its raw 24.8 representation.
    pub fn fixed(self, raw: i32) -> Self {
        self.int(raw)
    }

    /// Appends a string: length including the NUL, bytes, NUL, zero padding.
    pub fn string(mut self, value: &str) -> Self {
        let len = (value.len() as u32).wrapping_add(1);
        self.body.extend_from_slice(&len.to_ne_bytes());
        self.body.extend_from_slice(value.as_bytes());
        self.body.push(0);
        self.pad();
        self
    }

    /// Appends a null string (a zero length word and no content).
    pub fn null_string(self) -> Self {
        self.uint(0)
    }

    /// Appends a byte array: length, bytes, zero padding to a word boundary.
    pub fn array(mut self, value: &[u8]) -> Self {
        self.body
            .extend_from_slice(&(value.len() as u32).to_ne_bytes());
        self.body.extend_from_slice(value);
        self.pad();
        self
    }

    /// Appends an object id argument.
    pub fn object(self, id: u32) -> Self {
        self.uint(id)
    }

    /// Appends a typed new-id argument.
    pub fn new_id(self, id: u32) -> Self {
        self.uint(id)
    }

    /// Appends an untyped new-id argument as used by `wl_registry.bind`.
    pub fn bind_new_id(self, interface: &str, version: u32, id: u32) -> Self {
        self.string(interface).uint(version).uint(id)
    }

    /// Finishes the request and returns the encoded bytes including the header.
    pub fn finish(self) -> Vec<u8> {
        let size = HEADER_LEN + self.body.len();
        assert!(
            size <= usize::from(u16::MAX),
            "wayland message of {size} bytes exceeds the 16-bit size field"
        );
        let size = size as u32;
        let word1 = (size << 16) | u32::from(self.opcode);
        let mut out = Vec::with_capacity(HEADER_LEN + self.body.len());
        out.extend_from_slice(&self.object.to_ne_bytes());
        out.extend_from_slice(&word1.to_ne_bytes());
        out.extend_from_slice(&self.body);
        out
    }
}

/// A decoded incoming message (event) with its raw argument bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The object the message is addressed to.
    pub object: u32,
    /// The event or request opcode.
    pub opcode: u16,
    /// The argument bytes following the header.
    pub body: Vec<u8>,
}

fn word_at(buf: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes = buf.get(offset..end)?;
    let mut word = [0u8; 4];
    word.copy_from_slice(bytes);
    Some(u32::from_ne_bytes(word))
}

/// Removes every complete message from the front of `buf`.
///
/// A trailing partial message is left in the buffer. Returns an error when a
/// header declares a size below 8 bytes or one that is not a multiple of 4.
pub fn take_messages(buf: &mut Vec<u8>) -> Result<Vec<Message>, WireError> {
    let mut messages = Vec::new();
    let mut offset = 0usize;
    loop {
        let (Some(object), Some(word1)) = (word_at(buf, offset), word_at(buf, offset + 4)) else {
            break;
        };
        let size = (word1 >> 16) as usize;
        let opcode = (word1 & 0xFFFF) as u16;
        if size < HEADER_LEN {
            return Err(WireError(format!(
                "message for object {object} has size {size} below the header size"
            )));
        }
        if size % 4 != 0 {
            return Err(WireError(format!(
                "message for object {object} has size {size} not a multiple of 4"
            )));
        }
        let Some(body) = buf.get(offset + HEADER_LEN..offset + size) else {
            break;
        };
        messages.push(Message {
            object,
            opcode,
            body: body.to_vec(),
        });
        offset += size;
    }
    buf.drain(..offset);
    Ok(messages)
}

/// A bounds-checked cursor over a message body.
pub struct Reader<'a> {
    body: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// Creates a reader positioned at the start of `body`.
    pub fn new(body: &'a [u8]) -> Self {
        Reader { body, pos: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], WireError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| WireError("argument length overflow".to_string()))?;
        let slice = self.body.get(self.pos..end).ok_or_else(|| {
            WireError(format!(
                "truncated message: need {len} bytes at offset {}, body has {}",
                self.pos,
                self.body.len()
            ))
        })?;
        self.pos = end;
        Ok(slice)
    }

    fn padded(len: usize) -> Result<usize, WireError> {
        len.checked_add(3)
            .map(|n| n & !3)
            .ok_or_else(|| WireError("argument length overflow".to_string()))
    }

    /// Reads an unsigned 32-bit argument.
    pub fn uint(&mut self) -> Result<u32, WireError> {
        let bytes = self.take(4)?;
        let mut word = [0u8; 4];
        word.copy_from_slice(bytes);
        Ok(u32::from_ne_bytes(word))
    }

    /// Reads a signed 32-bit argument.
    pub fn int(&mut self) -> Result<i32, WireError> {
        let bytes = self.take(4)?;
        let mut word = [0u8; 4];
        word.copy_from_slice(bytes);
        Ok(i32::from_ne_bytes(word))
    }

    /// Reads a fixed-point argument and returns its raw 24.8 representation.
    pub fn fixed(&mut self) -> Result<i32, WireError> {
        self.int()
    }

    /// Reads a string argument; a zero length yields `None` (null string).
    ///
    /// The trailing NUL is stripped and invalid UTF-8 is replaced lossily.
    pub fn string(&mut self) -> Result<Option<String>, WireError> {
        let len = self.uint()? as usize;
        if len == 0 {
            return Ok(None);
        }
        let data = self.take(Self::padded(len)?)?;
        let text = data.get(..len - 1).unwrap_or(&[]);
        Ok(Some(String::from_utf8_lossy(text).into_owned()))
    }

    /// Reads a byte array argument.
    pub fn array(&mut self) -> Result<Vec<u8>, WireError> {
        let len = self.uint()? as usize;
        let data = self.take(Self::padded(len)?)?;
        Ok(data.get(..len).unwrap_or(&[]).to_vec())
    }

    /// Reads an object id argument.
    pub fn object(&mut self) -> Result<u32, WireError> {
        self.uint()
    }
}

/// Converts a raw 24.8 fixed-point value to its integer part (floor).
pub fn fixed_to_i32(raw: i32) -> i32 {
    raw >> 8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body_of(bytes: &[u8]) -> &[u8] {
        &bytes[HEADER_LEN..]
    }

    #[test]
    #[should_panic(expected = "exceeds the 16-bit size field")]
    fn finish_refuses_a_size_the_header_cannot_hold() {
        let _ = MessageBuilder::new(1, 0).array(&vec![0u8; 65532]).finish();
    }

    #[test]
    fn finish_declares_the_full_size_at_the_limit() {
        let buf = MessageBuilder::new(1, 0).array(&vec![0u8; 65520]).finish();
        let word1 = u32::from_ne_bytes(buf[4..8].try_into().unwrap());
        assert_eq!(buf.len(), 65532);
        assert_eq!((word1 >> 16) as usize, buf.len());
    }

    #[test]
    fn string_encoding_is_length_bytes_nul_and_padding() {
        let bytes = MessageBuilder::new(1, 0).string("wl_shm").finish();
        let body = body_of(&bytes);
        assert_eq!(body.len(), 12);
        assert_eq!(&body[..4], &7u32.to_ne_bytes());
        assert_eq!(&body[4..], b"wl_shm\0\0");
    }

    #[test]
    fn empty_string_is_one_nul_padded_to_a_word() {
        let bytes = MessageBuilder::new(1, 0).string("").finish();
        let body = body_of(&bytes);
        assert_eq!(body.len(), 8);
        assert_eq!(&body[..4], &1u32.to_ne_bytes());
        assert_eq!(&body[4..], &[0, 0, 0, 0]);
    }

    #[test]
    fn null_string_is_a_single_zero_word() {
        let bytes = MessageBuilder::new(1, 0).null_string().finish();
        assert_eq!(body_of(&bytes), &[0, 0, 0, 0]);
        let mut reader = Reader::new(body_of(&bytes));
        assert_eq!(reader.string(), Ok(None));
    }

    #[test]
    fn array_is_padded_to_a_word() {
        let bytes = MessageBuilder::new(1, 0).array(&[1, 2, 3, 4, 5]).finish();
        let body = body_of(&bytes);
        assert_eq!(body.len(), 12);
        assert_eq!(&body[..4], &5u32.to_ne_bytes());
        assert_eq!(&body[4..], &[1, 2, 3, 4, 5, 0, 0, 0]);
    }

    #[test]
    fn header_carries_object_size_and_opcode() {
        let bytes = MessageBuilder::new(3, 2).uint(7).finish();
        assert_eq!(bytes.len(), 12);
        assert_eq!(&bytes[..4], &3u32.to_ne_bytes());
        assert_eq!(&bytes[4..8], &((12u32 << 16) | 2).to_ne_bytes());
        assert_eq!(&bytes[8..], &7u32.to_ne_bytes());
    }

    #[test]
    fn bind_new_id_is_string_version_id() {
        let a = MessageBuilder::new(2, 0)
            .uint(5)
            .bind_new_id("wl_shm", 1, 9)
            .finish();
        let b = MessageBuilder::new(2, 0)
            .uint(5)
            .string("wl_shm")
            .uint(1)
            .new_id(9)
            .finish();
        assert_eq!(a, b);
    }

    #[test]
    fn round_trip_through_take_messages_and_reader() {
        let mut buf = MessageBuilder::new(10, 4)
            .uint(0xDEAD_BEEF)
            .int(-42)
            .fixed(-(256 * 3))
            .string("héllo")
            .array(&[9, 8, 7])
            .object(77)
            .finish();
        buf.extend(MessageBuilder::new(11, 1).finish());
        let messages = take_messages(&mut buf).unwrap();
        assert!(buf.is_empty());
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].object, 10);
        assert_eq!(messages[0].opcode, 4);
        let mut reader = Reader::new(&messages[0].body);
        assert_eq!(reader.uint(), Ok(0xDEAD_BEEF));
        assert_eq!(reader.int(), Ok(-42));
        assert_eq!(reader.fixed(), Ok(-(256 * 3)));
        assert_eq!(reader.string(), Ok(Some("héllo".to_string())));
        assert_eq!(reader.array(), Ok(vec![9, 8, 7]));
        assert_eq!(reader.object(), Ok(77));
        assert!(reader.uint().is_err());
        assert_eq!(
            messages[1],
            Message {
                object: 11,
                opcode: 1,
                body: Vec::new()
            }
        );
    }

    #[test]
    fn partial_message_stays_in_buffer() {
        let first = MessageBuilder::new(1, 0).uint(1).finish();
        let second = MessageBuilder::new(2, 3).uint(2).uint(3).finish();
        let mut buf = first.clone();
        buf.extend_from_slice(&second[..10]);
        let messages = take_messages(&mut buf).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(buf, &second[..10]);
        buf.extend_from_slice(&second[10..]);
        let messages = take_messages(&mut buf).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].object, 2);
        assert!(buf.is_empty());

        let mut tiny = vec![1, 0, 0];
        assert_eq!(take_messages(&mut tiny), Ok(Vec::new()));
        assert_eq!(tiny.len(), 3);
    }

    #[test]
    fn bad_sizes_are_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_ne_bytes());
        buf.extend_from_slice(&(4u32 << 16).to_ne_bytes());
        assert!(take_messages(&mut buf).is_err());

        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_ne_bytes());
        buf.extend_from_slice(&(10u32 << 16).to_ne_bytes());
        buf.extend_from_slice(&[0, 0, 0, 0]);
        assert!(take_messages(&mut buf).is_err());
    }

    #[test]
    fn reader_errors_on_truncated_data() {
        assert!(Reader::new(&[1, 2]).uint().is_err());
        assert!(Reader::new(&[]).int().is_err());

        let mut body = 100u32.to_ne_bytes().to_vec();
        body.extend_from_slice(b"abc\0");
        assert!(Reader::new(&body).string().is_err());
        assert!(Reader::new(&body).array().is_err());

        // Content present but padding missing.
        let mut body = 2u32.to_ne_bytes().to_vec();
        body.extend_from_slice(b"a\0");
        assert!(Reader::new(&body).string().is_err());

        let body = u32::MAX.to_ne_bytes().to_vec();
        assert!(Reader::new(&body).string().is_err());
        assert!(Reader::new(&body).array().is_err());
    }

    #[test]
    fn fixed_conversion_floors() {
        assert_eq!(fixed_to_i32(256 * 5), 5);
        assert_eq!(fixed_to_i32(256 * 5 + 128), 5);
        assert_eq!(fixed_to_i32(-256 * 5), -5);
        assert_eq!(fixed_to_i32(-1), -1);
    }

    #[test]
    fn wire_error_displays_its_message() {
        let err = WireError("boom".to_string());
        assert!(err.to_string().contains("boom"));
    }
}
