// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;
use std::path::Path;

use crate::json::{self, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Posture {
    Unknown,
    Closed,
    FoldedBack,
    Peek,
    Book,
    Flat,
    Tent,
}

impl Posture {
    fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Closed => "closed",
            Self::FoldedBack => "folded-back",
            Self::Peek => "peek",
            Self::Book => "book",
            Self::Flat => "flat",
            Self::Tent => "tent",
        }
    }

    fn holds(self, angle: f64) -> bool {
        match self {
            Self::Peek => (5.0..65.0).contains(&angle),
            Self::Book => (55.0..180.0).contains(&angle),
            Self::Flat => (170.0..205.0).contains(&angle),
            Self::Tent => (195.0..=360.0).contains(&angle),
            _ => false,
        }
    }
}

type Object = BTreeMap<String, Value>;

fn classify(sample: &Object, t_ms: i64, previous: Posture) -> Posture {
    use Posture::*;

    let sample_time = match sample.get("sample_t_ms") {
        None => t_ms,
        Some(Value::Int(time)) => *time,
        _ => return Unknown,
    };
    let age = i128::from(t_ms) - i128::from(sample_time);
    if !(0..=500).contains(&age) {
        return Unknown;
    }

    let angle = match sample.get("angle") {
        Some(Value::Int(angle)) if (0..=360).contains(angle) => *angle as f64,
        Some(Value::Float(angle)) if (0.0..=360.0).contains(angle) => *angle,
        _ => return Unknown,
    };

    match (sample.get("hall_closed"), sample.get("hall_folded")) {
        (Some(Value::Bool(true)), Some(Value::Bool(false))) if angle < 15.0 => Closed,
        (Some(Value::Bool(false)), Some(Value::Bool(true))) if angle >= 195.0 => FoldedBack,
        (Some(Value::Bool(false)), Some(Value::Bool(false))) => {
            if previous.holds(angle) {
                previous
            } else if angle < 60.0 {
                Peek
            } else if angle < 175.0 {
                Book
            } else if angle < 200.0 {
                Flat
            } else {
                Tent
            }
        }
        _ => Unknown,
    }
}

fn replay(samples: &[Value]) -> Result<(Posture, Vec<Value>), &'static str> {
    let mut previous = None;
    let mut transitions = Vec::new();
    for sample in samples {
        let Value::Object(sample) = sample else {
            return Err("expected sample object");
        };
        let Some(Value::Int(t_ms)) = sample.get("t_ms") else {
            return Err("expected integer t_ms");
        };
        let posture = classify(sample, *t_ms, previous.unwrap_or(Posture::Unknown));
        if previous != Some(posture) {
            transitions.push(Value::Object(BTreeMap::from([
                ("posture".into(), Value::Str(posture.name().into())),
                ("t_ms".into(), Value::Int(*t_ms)),
            ])));
        }
        previous = Some(posture);
    }
    Ok((previous.unwrap_or(Posture::Unknown), transitions))
}

pub fn run(path: Option<&Path>) -> Result<String, &'static str> {
    let (name, current, transitions) = if let Some(path) = path {
        let text = std::fs::read_to_string(path).map_err(|_| "unable to read UTF-8 trace")?;
        let Value::Object(mut root) = json::parse(&text)? else {
            return Err("expected trace object");
        };
        let name = match root.remove("name") {
            None | Some(Value::Null) => Value::Null,
            Some(value @ Value::Str(_)) => value,
            _ => return Err("expected string or null name"),
        };
        let Some(Value::Array(samples)) = root.remove("samples") else {
            return Err("expected samples array");
        };
        let (current, transitions) = replay(&samples)?;
        (name, current, transitions)
    } else {
        (
            Value::Str("no-sensors".into()),
            Posture::Unknown,
            Vec::new(),
        )
    };

    let mut line = json::to_canonical(&Value::Object(BTreeMap::from([
        ("current".into(), Value::Str(current.name().into())),
        ("name".into(), name),
        ("transitions".into(), Value::Array(transitions)),
    ])));
    line.push('\n');
    Ok(line)
}
