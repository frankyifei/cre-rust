//! Deterministic JSON output for the golden master.
//!
//! The golden files must compare byte-for-byte, so this writer keeps object
//! keys in insertion order and emits no optional whitespace. It exists instead
//! of a serde dependency (seam plan C3).

pub(crate) enum Value {
    Null,
    UInt(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(&'static str, Value)>),
}

impl Value {
    pub(crate) fn str(value: impl Into<String>) -> Self {
        Value::Str(value.into())
    }

    pub(crate) fn opt_str(value: Option<String>) -> Self {
        match value {
            Some(value) => Value::Str(value),
            None => Value::Null,
        }
    }

    pub(crate) fn bits(value: f32) -> Self {
        Value::UInt(u64::from(value.to_bits()))
    }

    pub(crate) fn write(&self, out: &mut String) {
        match self {
            Value::Null => out.push_str("null"),
            Value::UInt(value) => out.push_str(&value.to_string()),
            Value::Str(value) => write_escaped(out, value),
            Value::Arr(values) => {
                out.push('[');
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    value.write(out);
                }
                out.push(']');
            }
            Value::Obj(fields) => {
                out.push('{');
                for (index, (key, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write_escaped(out, key);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_escaped(out: &mut String, text: &str) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if (character as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => out.push(character),
        }
    }
    out.push('"');
}
