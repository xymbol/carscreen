use crate::Error;

/// Encodes text as UTF-8 followed by one `00` byte.
pub fn encode_string(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 1);
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out
}

/// Decodes the bytes before the first `00` (or all bytes, if there is none)
/// as UTF-8. Bytes after the first `00` are ignored.
pub fn decode_string(data: &[u8]) -> Result<String, Error> {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    std::str::from_utf8(&data[..end])
        .map(str::to_owned)
        .map_err(|_| Error::InvalidUtf8)
}

fn check_size(size: usize) -> Result<(), Error> {
    match size {
        1 | 2 | 4 | 8 => Ok(()),
        _ => Err(Error::InvalidUintSize(size)),
    }
}

/// Encodes `value` as an unsigned big-endian integer of `size` bytes
/// (1, 2, 4 or 8).
pub fn encode_uint(value: u64, size: usize) -> Result<Vec<u8>, Error> {
    check_size(size)?;
    if size < 8 && value >> (size * 8) != 0 {
        return Err(Error::OutOfRange {
            field: "value",
            value: i128::from(value),
        });
    }
    Ok(value.to_be_bytes()[8 - size..].to_vec())
}

/// Decodes an unsigned big-endian integer of exactly 1, 2, 4 or 8 bytes.
pub fn decode_uint(data: &[u8]) -> Result<u64, Error> {
    check_size(data.len())?;
    Ok(data.iter().fold(0, |acc, &b| (acc << 8) | u64::from(b)))
}

/// Decodes a packed list of unsigned 16-bit big-endian integers.
pub fn decode_uint16_list(data: &[u8]) -> Result<Vec<u16>, Error> {
    if data.is_empty() {
        return Err(Error::Empty("16-bit list"));
    }
    let (pairs, odd) = data.as_chunks::<2>();
    if !odd.is_empty() {
        return Err(Error::OddLength(data.len()));
    }
    Ok(pairs.iter().map(|&pair| u16::from_be_bytes(pair)).collect())
}
