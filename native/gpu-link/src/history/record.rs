// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Codec, Entry, EntryKind, HistoryError, Stats, MAX_TEXT_BYTES};

pub(super) fn validate(entry: &Entry) -> Result<(), HistoryError> {
    if entry.text.len() > MAX_TEXT_BYTES {
        Err(HistoryError::TooLarge)
    } else {
        Ok(())
    }
}

pub(super) fn encode(entry: &Entry, codec: &dyn Codec) -> Result<Vec<u8>, HistoryError> {
    validate(entry)?;
    let mut plain = Vec::with_capacity(9 + entry.text.len());
    plain.extend_from_slice(&entry.at_unix.to_le_bytes());
    plain.push(entry.kind as u8);
    plain.extend_from_slice(entry.text.as_bytes());
    let encoded = codec.encode(&plain);
    let len = u32::try_from(encoded.len()).map_err(|_| HistoryError::TooLarge)?;
    let mut record = Vec::with_capacity(4 + encoded.len());
    record.extend_from_slice(&len.to_le_bytes());
    record.extend_from_slice(&encoded);
    Ok(record)
}

/// Returns complete records and their end offset. Only an incomplete final
/// length prefix or payload is recoverable; complete invalid records fail.
pub(super) fn parse(bytes: &[u8], codec: &dyn Codec) -> Result<(Vec<Entry>, usize), HistoryError> {
    let mut entries = Vec::new();
    let mut offset = 0;
    while bytes.len() - offset >= 4 {
        let len = u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        let payload = offset + 4;
        if len > bytes.len() - payload {
            break;
        }
        let end = payload + len;
        let plain = codec.decode(&bytes[payload..end])?;
        if plain.len() < 9 || plain.len() - 9 > MAX_TEXT_BYTES {
            return Err(HistoryError::Corrupt);
        }
        let at_unix = i64::from_le_bytes(plain[..8].try_into().unwrap());
        let kind = EntryKind::from_u8(plain[8]).ok_or(HistoryError::Corrupt)?;
        let text = std::str::from_utf8(&plain[9..]).map_err(|_| HistoryError::Corrupt)?;
        entries.push(Entry {
            at_unix,
            kind,
            text: text.to_owned(),
        });
        offset = end;
    }
    Ok((entries, offset))
}

pub(super) fn stats(entries: &[Entry], bytes: u64) -> Stats {
    Stats {
        entries: entries.len() as u64,
        bytes,
        oldest_unix: entries.iter().map(|entry| entry.at_unix).min().unwrap_or(0),
    }
}
