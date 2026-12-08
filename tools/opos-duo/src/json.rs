// SPDX-License-Identifier: GPL-3.0-or-later
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}
#[derive(Debug, PartialEq)]
pub struct JsonError {
    pub pos: usize,
    pub msg: String,
}
impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.msg, self.pos)
    }
}
impl std::error::Error for JsonError {}
impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.as_object()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
    pub fn as_str(&self) -> Option<&str> {
        if let Self::Str(v) = self {
            Some(v)
        } else {
            None
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        if let Self::Int(v) = self {
            Some(*v)
        } else {
            None
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        if let Self::Bool(v) = self {
            Some(*v)
        } else {
            None
        }
    }
    pub fn as_array(&self) -> Option<&[Json]> {
        if let Self::Arr(v) = self {
            Some(v)
        } else {
            None
        }
    }
    pub fn as_object(&self) -> Option<&[(String, Json)]> {
        if let Self::Obj(v) = self {
            Some(v)
        } else {
            None
        }
    }
}
struct Parser<'a> {
    text: &'a str,
    pos: usize,
}
impl Parser<'_> {
    fn err<T>(&self, msg: &str) -> Result<T, JsonError> {
        Err(JsonError {
            pos: self.pos,
            msg: msg.into(),
        })
    }
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.pos += 1;
        }
    }
    fn take(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn hex(&mut self) -> Result<u16, JsonError> {
        let mut n = 0;
        for _ in 0..4 {
            let d = self.peek().and_then(|b| (b as char).to_digit(16));
            match d {
                Some(d) => {
                    n = n * 16 + d as u16;
                    self.pos += 1;
                }
                None => return self.err("invalid Unicode escape"),
            }
        }
        Ok(n)
    }
    fn string(&mut self) -> Result<String, JsonError> {
        if !self.take(b'"') {
            return self.err("expected string");
        }
        let mut s = String::new();
        loop {
            match self.peek() {
                None => return self.err("unterminated string"),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(s);
                }
                Some(0..=31) => return self.err("control character in string"),
                Some(b'\\') => {
                    self.pos += 1;
                    let c = match self.peek() {
                        Some(b'"') => '"',
                        Some(b'\\') => '\\',
                        Some(b'/') => '/',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            self.pos += 1;
                            let first = self.hex()?;
                            let code = if (0xd800..=0xdbff).contains(&first) {
                                if !self.take(b'\\') || !self.take(b'u') {
                                    return self.err("missing low surrogate");
                                }
                                let low = self.hex()?;
                                if !(0xdc00..=0xdfff).contains(&low) {
                                    return self.err("invalid low surrogate");
                                }
                                0x10000 + ((first as u32 - 0xd800) << 10) + low as u32 - 0xdc00
                            } else {
                                first as u32
                            };
                            match char::from_u32(code) {
                                Some(c) => {
                                    s.push(c);
                                    continue;
                                }
                                None => return self.err("invalid surrogate"),
                            }
                        }
                        _ => return self.err("invalid escape"),
                    };
                    self.pos += 1;
                    s.push(c);
                }
                _ => {
                    let c = self.text[self.pos..].chars().next().unwrap();
                    self.pos += c.len_utf8();
                    s.push(c);
                }
            }
        }
    }
    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.ws();
        match self.peek() {
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b'[' | b'{') => {
                if depth >= 64 {
                    return self.err("nesting exceeds 64");
                }
                let object = self.take(b'{');
                if !object {
                    self.pos += 1;
                }
                let end = if object { b'}' } else { b']' };
                let mut arr = Vec::new();
                let mut obj = Vec::new();
                self.ws();
                if self.take(end) {
                    return Ok(if object {
                        Json::Obj(obj)
                    } else {
                        Json::Arr(arr)
                    });
                }
                loop {
                    self.ws();
                    if object {
                        let key = self.string()?;
                        if obj.iter().any(|(k, _)| k == &key) {
                            return self.err("duplicate object key");
                        }
                        self.ws();
                        if !self.take(b':') {
                            return self.err("expected colon");
                        }
                        obj.push((key, self.value(depth + 1)?));
                    } else {
                        arr.push(self.value(depth + 1)?);
                    }
                    self.ws();
                    if self.take(end) {
                        break;
                    }
                    if !self.take(b',') {
                        return self.err("expected comma or closing delimiter");
                    }
                }
                Ok(if object {
                    Json::Obj(obj)
                } else {
                    Json::Arr(arr)
                })
            }
            Some(b'-' | b'0'..=b'9') => {
                let start = self.pos;
                self.take(b'-');
                if !self.take(b'0') {
                    if !matches!(self.peek(), Some(b'1'..=b'9')) {
                        return self.err("expected digit");
                    }
                    while matches!(self.peek(), Some(b'0'..=b'9')) {
                        self.pos += 1;
                    }
                }
                let mut float = false;
                if self.take(b'.') {
                    float = true;
                    let begin = self.pos;
                    while matches!(self.peek(), Some(b'0'..=b'9')) {
                        self.pos += 1;
                    }
                    if begin == self.pos {
                        return self.err("expected fractional digit");
                    }
                }
                if matches!(self.peek(), Some(b'e' | b'E')) {
                    float = true;
                    self.pos += 1;
                    if matches!(self.peek(), Some(b'+' | b'-')) {
                        self.pos += 1;
                    }
                    let begin = self.pos;
                    while matches!(self.peek(), Some(b'0'..=b'9')) {
                        self.pos += 1;
                    }
                    if begin == self.pos {
                        return self.err("expected exponent digit");
                    }
                }
                let n = &self.text[start..self.pos];
                if !float {
                    if let Ok(i) = n.parse() {
                        return Ok(Json::Int(i));
                    }
                }
                match n.parse::<f64>() {
                    Ok(f) if f.is_finite() => Ok(Json::Float(f)),
                    _ => self.err("number out of range"),
                }
            }
            _ => {
                for (word, value) in [
                    ("null", Json::Null),
                    ("true", Json::Bool(true)),
                    ("false", Json::Bool(false)),
                ] {
                    if self.text[self.pos..].starts_with(word) {
                        self.pos += word.len();
                        return Ok(value);
                    }
                }
                self.err("expected JSON value")
            }
        }
    }
}
pub fn parse(text: &str) -> Result<Json, JsonError> {
    let mut p = Parser { text, pos: 0 };
    let v = p.value(0)?;
    p.ws();
    if p.pos != text.len() {
        return p.err("trailing characters");
    }
    Ok(v)
}
fn quote(s: &str, out: &mut String) {
    use fmt::Write;
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                write!(out, "\\u{:04x}", c as u32).unwrap();
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
fn render(v: &Json, depth: usize, out: &mut String) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Int(i) => out.push_str(&i.to_string()),
        Json::Float(f) => {
            if !f.is_finite() {
                out.push_str("null");
            } else {
                let s = f.to_string();
                out.push_str(&s);
                if !s.contains(['.', 'e', 'E']) {
                    out.push_str(".0");
                }
            }
        }
        Json::Str(s) => quote(s, out),
        Json::Arr(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                out.push('\n');
                out.push_str(&"  ".repeat(depth + 1));
                render(v, depth + 1, out);
            }
            if !a.is_empty() {
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
            }
            out.push(']');
        }
        Json::Obj(a) => {
            out.push('{');
            for (i, (k, v)) in a.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                out.push('\n');
                out.push_str(&"  ".repeat(depth + 1));
                quote(k, out);
                out.push_str(": ");
                render(v, depth + 1, out);
            }
            if !a.is_empty() {
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
            }
            out.push('}');
        }
    }
}
pub fn to_string_pretty(v: &Json) -> String {
    let mut s = String::new();
    render(v, 0, &mut s);
    s.push('\n');
    s
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_round_trip() {
        let v = parse(r#"{"a":[null,true,false,{"x":"hello\n\u0000"}],"b":1.25}"#).unwrap();
        let s = to_string_pretty(&v);
        assert!(s.ends_with('\n'));
        assert_eq!(parse(&s).unwrap(), v);
        assert!(s.starts_with("{\n  \"a\": ["));
    }
    #[test]
    fn strict_rejections() {
        for s in [
            "null true",
            "01",
            "-01",
            "1.",
            "1e",
            "+1",
            "[1,]",
            "{\"a\":1,\"a\":2}",
            "\"a\nb\"",
            r#""\uD800""#,
            r#""\uDC00""#,
            r#""\uD800\u0041""#,
            "1e9999",
        ] {
            assert!(parse(s).is_err(), "{s}");
        }
        assert!(parse(&format!("{}0{}", "[".repeat(65), "]".repeat(65))).is_err());
        assert!(parse(&format!("{}0{}", "[".repeat(64), "]".repeat(64))).is_ok());
    }
    #[test]
    fn unicode() {
        assert_eq!(
            parse(r#""\u0041\u00e9\uD83D\uDE00""#).unwrap(),
            Json::Str("Aé😀".into())
        );
    }
    #[test]
    fn large_integers() {
        for i in [
            i64::MAX - 1,
            64 * 1024 * 1024 * 1024,
            239 * 1024 * 1024 * 1024,
        ] {
            assert_eq!(
                parse(&to_string_pretty(&Json::Int(i))).unwrap(),
                Json::Int(i)
            );
        }
    }
}
