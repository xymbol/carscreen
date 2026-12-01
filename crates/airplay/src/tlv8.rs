use crate::{Error, Result};

const MAX_CHUNK: usize = 255;

/// One TLV8 entry: a type and its (possibly fragmented on the wire) value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tlv8Item {
    pub kind: u8,
    pub value: Vec<u8>,
}

impl Tlv8Item {
    pub fn new(kind: u8, value: impl Into<Vec<u8>>) -> Self {
        Self {
            kind,
            value: value.into(),
        }
    }
}

/// Writes items in order, splitting values longer than 255 bytes into
/// consecutive items of the same type. Does not insert separators.
pub fn tlv8_encode(items: &[Tlv8Item]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        if item.value.is_empty() {
            out.extend([item.kind, 0]);
            continue;
        }
        for chunk in item.value.chunks(MAX_CHUNK) {
            out.push(item.kind);
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
        }
    }
    out
}

/// Reads items in order, joining an item onto the previous one only when
/// that previous item was a full 255-byte fragment of the same type.
pub fn tlv8_decode(data: &[u8]) -> Result<Vec<Tlv8Item>> {
    let mut items: Vec<Tlv8Item> = Vec::new();
    let mut previous_full: Option<u8> = None;
    let mut rest = data;
    while let Some((&kind, tail)) = rest.split_first() {
        let (&len, tail) = tail.split_first().ok_or(Error::Truncated("TLV8 item"))?;
        let len = usize::from(len);
        if tail.len() < len {
            return Err(Error::Truncated("TLV8 item"));
        }
        let (value, tail) = tail.split_at(len);
        match items.last_mut() {
            Some(last) if previous_full == Some(kind) => last.value.extend_from_slice(value),
            _ => items.push(Tlv8Item::new(kind, value)),
        }
        previous_full = (len == MAX_CHUNK).then_some(kind);
        rest = tail;
    }
    Ok(items)
}
