//! Encrypted framing on the control and events channels.

use crate::keys::{TAG_LEN, check_key, next_counter, open, seal_into};
use crate::{Error, Result};

/// The standard HomeKit limit on plaintext bytes per frame.
pub const DEFAULT_MAX_CHUNK: usize = 1024;
const LENGTH_LEN: usize = 2;

/// Bytes to send and the next unused counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    pub data: Vec<u8>,
    pub counter: u64,
}

/// Plaintext of every complete frame, the next counter, and the bytes of a
/// trailing incomplete frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened<'a> {
    pub plaintext: Vec<u8>,
    pub counter: u64,
    pub rest: &'a [u8],
}

/// Splits `plaintext` into chunks of at most `max_chunk` bytes (1 to 65535)
/// and seals each as one frame with consecutive counters.
pub fn seal_frames(key: &[u8], counter: u64, plaintext: &[u8], max_chunk: usize) -> Result<Sealed> {
    let key = check_key(key)?;
    if !(1..=usize::from(u16::MAX)).contains(&max_chunk) {
        return Err(Error::OutOfRange("max_chunk"));
    }
    let chunks = plaintext.len().div_ceil(max_chunk);
    let mut data = Vec::with_capacity(plaintext.len() + chunks * (LENGTH_LEN + TAG_LEN));
    let mut counter = counter;
    for chunk in plaintext.chunks(max_chunk) {
        let length = (chunk.len() as u16).to_le_bytes();
        data.extend_from_slice(&length);
        seal_into(key, counter, &length, chunk, &mut data)?;
        counter = next_counter(counter)?;
    }
    Ok(Sealed { data, counter })
}

/// Opens every complete frame at the start of `data`.
pub fn open_frames<'a>(key: &[u8], counter: u64, data: &'a [u8]) -> Result<Opened<'a>> {
    let key = check_key(key)?;
    let mut plaintext = Vec::new();
    let mut counter = counter;
    let mut rest = data;
    while rest.len() >= LENGTH_LEN {
        let length = [rest[0], rest[1]];
        let total = LENGTH_LEN + usize::from(u16::from_le_bytes(length)) + TAG_LEN;
        if rest.len() < total {
            break;
        }
        plaintext.extend(open(key, counter, &length, &rest[LENGTH_LEN..total])?);
        counter = next_counter(counter)?;
        rest = &rest[total..];
    }
    Ok(Opened {
        plaintext,
        counter,
        rest,
    })
}
