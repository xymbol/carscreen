//! Small helpers for building and reading property lists.

use anyhow::{Context, Result};
use plist::{Dictionary, Value};

pub fn encode(value: &Value) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    plist::to_writer_binary(&mut out, value)?;
    Ok(out)
}

pub fn decode(data: &[u8]) -> Result<Value> {
    plist::from_bytes(data).context("bad property list")
}

pub fn decode_dict(data: &[u8]) -> Result<Dictionary> {
    decode(data)?
        .into_dictionary()
        .context("property list is not a dictionary")
}

pub fn dict<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Dictionary(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    )
}

pub fn int(n: i64) -> Value {
    Value::Integer(n.into())
}

/// An integer value, whether stored signed, unsigned or as a whole real.
pub fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Integer(i) => i
            .as_signed()
            .or_else(|| i.as_unsigned().and_then(|u| i64::try_from(u).ok())),
        Value::Real(r) if r.fract() == 0.0 => Some(*r as i64),
        Value::Boolean(b) => Some(i64::from(*b)),
        _ => None,
    }
}

pub fn get_int(dict: &Dictionary, key: &str) -> Option<i64> {
    dict.get(key).and_then(as_int)
}

pub fn get_str<'a>(dict: &'a Dictionary, key: &str) -> Option<&'a str> {
    dict.get(key).and_then(Value::as_string)
}

pub fn get_array<'a>(dict: &'a Dictionary, key: &str) -> &'a [Value] {
    dict.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
