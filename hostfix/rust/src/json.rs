// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\n', '\r']);
    }

    fn take(&mut self, prefix: &str) -> bool {
        if let Some(rest) = self.rest.strip_prefix(prefix) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn peek(&self) -> Option<u8> {
        self.rest.as_bytes().first().copied()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.rest.chars().next()?;
        self.rest = &self.rest[ch.len_utf8()..];
        Some(ch)
    }

    fn hex_quad(&mut self) -> Result<u16, &'static str> {
        let hex = self.rest.get(..4).ok_or("invalid Unicode escape")?;
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("invalid Unicode escape");
        }
        let code = u16::from_str_radix(hex, 16).map_err(|_| "invalid Unicode escape")?;
        self.rest = &self.rest[4..];
        Ok(code)
    }

    fn unicode_escape(&mut self) -> Result<char, &'static str> {
        let first = self.hex_quad()?;
        let code = if (0xd800..=0xdbff).contains(&first) {
            if !self.take("\\u") {
                return Err("expected low surrogate");
            }
            let second = self.hex_quad()?;
            if !(0xdc00..=0xdfff).contains(&second) {
                return Err("expected low surrogate");
            }
            0x10000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00)
        } else {
            u32::from(first)
        };
        char::from_u32(code).ok_or("invalid Unicode scalar")
    }

    fn string(&mut self) -> Result<String, &'static str> {
        if !self.take("\"") {
            return Err("expected string");
        }
        let mut out = String::new();
        while let Some(ch) = self.next_char() {
            match ch {
                '"' => return Ok(out),
                '\\' => out.push(match self.next_char() {
                    Some('"') => '"',
                    Some('\\') => '\\',
                    Some('/') => '/',
                    Some('b') => '\x08',
                    Some('f') => '\x0c',
                    Some('n') => '\n',
                    Some('r') => '\r',
                    Some('t') => '\t',
                    Some('u') => self.unicode_escape()?,
                    _ => return Err("invalid string escape"),
                }),
                '\0'..='\x1f' => return Err("unescaped control character"),
                _ => out.push(ch),
            }
        }
        Err("unterminated string")
    }

    fn digits(&mut self) -> Result<(), &'static str> {
        let rest = self.rest.trim_start_matches(|ch: char| ch.is_ascii_digit());
        if rest.len() == self.rest.len() {
            return Err("expected digit");
        }
        self.rest = rest;
        Ok(())
    }

    fn number(&mut self) -> Result<Value, &'static str> {
        let start = self.rest;
        self.take("-");
        if !self.take("0") {
            self.digits()?;
        }
        let fraction = self.take(".");
        if fraction {
            self.digits()?;
        }
        let exponent = self.take("e") || self.take("E");
        if exponent {
            if !self.take("+") {
                self.take("-");
            }
            self.digits()?;
        }
        let token = &start[..start.len() - self.rest.len()];
        if fraction || exponent {
            let number = token.parse::<f64>().map_err(|_| "invalid float")?;
            if !number.is_finite() {
                return Err("float out of range");
            }
            Ok(Value::Float(number))
        } else {
            token
                .parse()
                .map(Value::Int)
                .map_err(|_| "integer out of range")
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, &'static str> {
        // Bound both parser recursion and recursive drop of a partially parsed value.
        if depth >= 128 {
            return Err("JSON nesting limit exceeded");
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Value::Str),
            Some(b't') if self.take("true") => Ok(Value::Bool(true)),
            Some(b'f') if self.take("false") => Ok(Value::Bool(false)),
            Some(b'n') if self.take("null") => Ok(Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err("expected JSON value"),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, &'static str> {
        self.take("{");
        self.skip_ws();
        let mut object = BTreeMap::new();
        if !self.take("}") {
            loop {
                let key = self.string()?;
                self.skip_ws();
                if !self.take(":") {
                    return Err("expected colon");
                }
                let value = self.value(depth + 1)?;
                if object.insert(key, value).is_some() {
                    return Err("duplicate object key");
                }
                self.skip_ws();
                if self.take("}") {
                    break;
                }
                if !self.take(",") {
                    return Err("expected comma or closing brace");
                }
                self.skip_ws();
            }
        }
        Ok(Value::Object(object))
    }

    fn array(&mut self, depth: usize) -> Result<Value, &'static str> {
        self.take("[");
        self.skip_ws();
        let mut items = Vec::new();
        if !self.take("]") {
            loop {
                items.push(self.value(depth + 1)?);
                self.skip_ws();
                if self.take("]") {
                    break;
                }
                if !self.take(",") {
                    return Err("expected comma or closing bracket");
                }
            }
        }
        Ok(Value::Array(items))
    }
}

pub fn parse(text: &str) -> Result<Value, &'static str> {
    let mut parser = Parser { rest: text };
    let value = parser.value(0)?;
    parser.skip_ws();
    if !parser.rest.is_empty() {
        return Err("trailing data");
    }
    Ok(value)
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for unit in text.encode_utf16() {
        match unit {
            0x22 => out.push_str("\\\""),
            0x5c => out.push_str("\\\\"),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            0x0a => out.push_str("\\n"),
            0x0d => out.push_str("\\r"),
            0x09 => out.push_str("\\t"),
            0x20..=0x7e => out.push(char::from(unit as u8)),
            _ => {
                // Formatting into a String cannot return a formatting error.
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out.push('"');
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(number) => {
            let _ = write!(out, "{number}");
        }
        Value::Float(number) => {
            let _ = write!(out, "{number:?}");
        }
        Value::Str(text) => write_string(out, text),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(object) => {
            out.push('{');
            for (index, (key, item)) in object.iter().enumerate() {
                if index != 0 {
                    out.push(',');
                }
                write_string(out, key);
                out.push(':');
                write_value(out, item);
            }
            out.push('}');
        }
    }
}

pub fn to_canonical(value: &Value) -> String {
    let mut output = String::new();
    write_value(&mut output, value);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_sorted_keys() {
        let value = parse(r#"{"c":"x","b":[true,null,1.0],"a":-0}"#).unwrap();
        let canonical = to_canonical(&value);
        assert_eq!(canonical, r#"{"a":0,"b":[true,null,1.0],"c":"x"}"#);
        assert_eq!(parse(&canonical).unwrap(), value);
    }

    #[test]
    fn canonical_escapes() {
        let text = Value::Str("\"\\/\x08\x0c\n\r\t\x00\x1f ~\x7fé😀".into());
        let expected = r#""\"\\/\b\f\n\r\t\u0000\u001f ~\u007f\u00e9\ud83d\ude00""#;
        assert_eq!(to_canonical(&text), expected);
        assert_eq!(parse(expected).unwrap(), text);
    }

    #[test]
    fn rejects_duplicate_decoded_keys() {
        for text in [
            r#"{"x":1,"x":2}"#,
            r#"[{"x":1,"\u0078":2}]"#,
            r#"{"😀":1,"\ud83d\ude00":2}"#,
        ] {
            assert_eq!(parse(text), Err("duplicate object key"));
        }
    }

    #[test]
    fn rejects_malformed_json() {
        for text in [
            "\u{feff}{}",
            "true false",
            "[0,]",
            r#"{"x":0,}"#,
            "\"raw\tcontrol\"",
            r#""\q""#,
            r#""\ud800""#,
            r#""\udc00""#,
            r#""\ud800\u0041""#,
            r#""\u12éé""#,
            r#""\u123é""#,
            r#""\ud800\u123é""#,
            r#""\u+123""#,
            "01",
            "-01",
            "+1",
            "1.",
            ".1",
            "1e",
            "1e+",
            "NaN",
            "Infinity",
            "-Infinity",
        ] {
            assert!(parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn parses_i64_only_for_integer_tokens() {
        assert_eq!(parse("-9223372036854775808"), Ok(Value::Int(i64::MIN)));
        assert_eq!(parse("9223372036854775807"), Ok(Value::Int(i64::MAX)));
        assert_eq!(parse("-0"), Ok(Value::Int(0)));
        assert_eq!(parse("1.0"), Ok(Value::Float(1.0)));
        assert_eq!(parse("1e3"), Ok(Value::Float(1000.0)));
        assert!(parse("[9223372036854775808]").is_err());
        assert!(parse(r#"{"x":-9223372036854775809}"#).is_err());
    }

    #[test]
    fn rounds_binary64_and_preserves_negative_underflow() {
        assert_eq!(
            parse("360.000000000000028421709430404007434844970703125"),
            Ok(Value::Float(360.0))
        );
        assert_eq!(
            parse("360.0000000000000284217094304040074348449707031251"),
            Ok(Value::Float(f64::from_bits(360.0f64.to_bits() + 1)))
        );
        let Ok(Value::Float(number)) = parse("-1e-400") else {
            panic!("expected a float");
        };
        assert_eq!(number.to_bits(), (-0.0f64).to_bits());
        assert_eq!(parse("1.7976931348623157e308"), Ok(Value::Float(f64::MAX)));
        assert!(parse("1e400").is_err());
    }

    #[test]
    fn limits_nesting() {
        assert!(parse(&format!("{}0{}", "[".repeat(100), "]".repeat(100))).is_ok());
        assert!(parse(&format!("{}0{}", "[".repeat(100_000), "]".repeat(100_000))).is_err());
    }
}
