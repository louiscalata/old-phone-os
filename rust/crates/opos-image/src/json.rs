// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;
#[derive(Debug)]
pub(crate) enum Value {
    String(String),
    Number(String),
    Object(BTreeMap<String, Value>),
    Other,
}
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
pub(crate) fn parse(text: &str) -> Result<Value, ()> {
    let mut r = Reader {
        bytes: text.as_bytes(),
        pos: 0,
    };
    let v = r.value(0)?;
    r.space();
    if r.pos != r.bytes.len() {
        return Err(());
    }
    Ok(v)
}
impl Reader<'_> {
    fn space(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        {
            self.pos += 1;
        }
    }
    fn take(&mut self, b: u8) -> Result<(), ()> {
        if self.bytes.get(self.pos) == Some(&b) {
            self.pos += 1;
            Ok(())
        } else {
            Err(())
        }
    }
    fn hex(&mut self) -> Result<u16, ()> {
        let mut n = 0;
        for _ in 0..4 {
            let b = *self.bytes.get(self.pos).ok_or(())?;
            self.pos += 1;
            n = n * 16 + (b as char).to_digit(16).ok_or(())? as u16;
        }
        Ok(n)
    }
    fn string(&mut self) -> Result<String, ()> {
        self.take(b'"')?;
        let mut result = String::new();
        loop {
            match *self.bytes.get(self.pos).ok_or(())? {
                b'"' => {
                    self.pos += 1;
                    return Ok(result);
                }
                b'\\' => {
                    self.pos += 1;
                    let b = *self.bytes.get(self.pos).ok_or(())?;
                    self.pos += 1;
                    result.push(match b {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let first = self.hex()?;
                            let code = if (0xd800..=0xdbff).contains(&first) {
                                self.take(b'\\')?;
                                self.take(b'u')?;
                                let second = self.hex()?;
                                if !(0xdc00..=0xdfff).contains(&second) {
                                    return Err(());
                                }
                                0x10000 + ((first as u32 - 0xd800) << 10) + (second as u32 - 0xdc00)
                            } else {
                                first as u32
                            };
                            char::from_u32(code).ok_or(())?
                        }
                        _ => return Err(()),
                    });
                }
                0..=31 => return Err(()),
                _ => {
                    let rest = &self.bytes[self.pos..];
                    let len = rest
                        .iter()
                        .position(|b| matches!(b, b'"' | b'\\' | 0..=31))
                        .unwrap_or(rest.len());
                    result.push_str(std::str::from_utf8(&rest[..len]).map_err(|_| ())?);
                    self.pos += len;
                }
            }
        }
    }
    fn value(&mut self, depth: usize) -> Result<Value, ()> {
        if depth > 64 {
            return Err(());
        }
        self.space();
        match self.bytes.get(self.pos).ok_or(())? {
            b'"' => Ok(Value::String(self.string()?)),
            b'{' => {
                self.pos += 1;
                self.space();
                let mut map = BTreeMap::new();
                if self.bytes.get(self.pos) == Some(&b'}') {
                    self.pos += 1;
                    return Ok(Value::Object(map));
                }
                loop {
                    self.space();
                    let key = self.string()?;
                    self.space();
                    self.take(b':')?;
                    let value = self.value(depth + 1)?;
                    if map.insert(key, value).is_some() {
                        return Err(());
                    }
                    self.space();
                    if self.take(b'}').is_ok() {
                        break;
                    }
                    self.take(b',')?;
                }
                Ok(Value::Object(map))
            }
            b'[' => {
                self.pos += 1;
                self.space();
                if self.take(b']').is_ok() {
                    return Ok(Value::Other);
                }
                loop {
                    self.value(depth + 1)?;
                    self.space();
                    if self.take(b']').is_ok() {
                        break;
                    }
                    self.take(b',')?;
                }
                Ok(Value::Other)
            }
            b't' | b'f' | b'n' => {
                let rest = &self.bytes[self.pos..];
                let literal = if rest.starts_with(b"true") {
                    4
                } else if rest.starts_with(b"false") {
                    5
                } else if rest.starts_with(b"null") {
                    4
                } else {
                    return Err(());
                };
                self.pos += literal;
                Ok(Value::Other)
            }
            b'-' | b'0'..=b'9' => {
                let start = self.pos;
                if self.bytes.get(self.pos) == Some(&b'-') {
                    self.pos += 1;
                }
                match self.bytes.get(self.pos) {
                    Some(b'0') => self.pos += 1,
                    Some(b'1'..=b'9') => {
                        self.pos += 1;
                        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                            self.pos += 1;
                        }
                    }
                    _ => return Err(()),
                }
                for marker in *b".e" {
                    let b = self.bytes.get(self.pos).copied();
                    if b == Some(marker) || (marker == b'e' && b == Some(b'E')) {
                        self.pos += 1;
                        if marker == b'e' && matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                            self.pos += 1;
                        }
                        let digits = self.pos;
                        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                            self.pos += 1;
                        }
                        if self.pos == digits {
                            return Err(());
                        }
                    }
                }
                Ok(Value::Number(
                    std::str::from_utf8(&self.bytes[start..self.pos])
                        .map_err(|_| ())?
                        .into(),
                ))
            }
            _ => Err(()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_multibyte_string() {
        use std::time::{Duration, Instant};

        let run = "é水🦀".repeat(18_000);
        let input = format!("\"{run}\\n{run}\"");
        let expected = format!("{run}\n{run}");
        let start = Instant::now();
        let parsed = parse(&input);
        let elapsed = start.elapsed();
        eprintln!("{}-byte JSON string parsed in {elapsed:?}", input.len());
        let Value::String(actual) = parsed.unwrap() else {
            panic!("expected a JSON string");
        };
        assert_eq!(actual, expected);
        assert!(
            elapsed < Duration::from_millis(250),
            "parse took {elapsed:?}"
        );
    }

    #[test]
    fn strict_json() {
        for bad in [
            "",
            "{} trailing",
            "{\"x\":1,}",
            "{\"x\":01}",
            "[true,]",
            "\"\\uD800\"",
            "{\"x\":1,\"x\":2}",
            "1.",
            "1e+",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(r#"{"unknown":[true,false,null,-1.2e+3,{"x":"\uD83D\uDE00"}]}"#).is_ok());
    }
}
