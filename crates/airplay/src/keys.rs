use std::str::FromStr;

use chacha20poly1305::{AeadInPlace, ChaCha20Poly1305, Key, KeyInit, Nonce, Tag};
use hkdf::Hkdf;
use sha2::Sha512;

use crate::{Error, Result};

pub const KEY_LEN: usize = 32;
pub const NONCE_LEN: usize = 12;
pub const TAG_LEN: usize = 16;
const MAX_HKDF_LEN: usize = 255 * 64;

/// HKDF-SHA-512 (RFC 5869), extract then expand. `length` is 1 to 16320.
pub fn hkdf_sha512(salt: &str, ikm: &[u8], info: &str, length: usize) -> Result<Vec<u8>> {
    if !(1..=MAX_HKDF_LEN).contains(&length) {
        return Err(Error::OutOfRange("length"));
    }
    let mut okm = vec![0; length];
    Hkdf::<Sha512>::new(Some(salt.as_bytes()), ikm)
        .expand(info.as_bytes(), &mut okm)
        .map_err(|_| Error::OutOfRange("length"))?;
    Ok(okm)
}

/// One of the encrypted TCP connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Control,
    Events,
    Screen { stream_connection_id: u64 },
}

impl Channel {
    /// Builds a channel from its name (`control`, `events` or `screen`). The
    /// stream id is required for `screen` and ignored otherwise.
    pub fn parse(name: &str, stream_connection_id: Option<u64>) -> Result<Self> {
        match name {
            "control" => Ok(Channel::Control),
            "events" => Ok(Channel::Events),
            "screen" => stream_connection_id
                .map(|stream_connection_id| Channel::Screen {
                    stream_connection_id,
                })
                .ok_or(Error::MissingStreamId),
            other => Err(Error::UnknownChannel(other.to_owned())),
        }
    }
}

/// Which end of the channel's request direction this side is. The client
/// sends requests, whoever opened the TCP connection: the phone on `control`
/// and `screen`, the head unit on `events`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Sends requests; reads with the first key, writes with the second.
    Client,
    /// Answers requests; reads with the second key, writes with the first.
    Server,
}

impl FromStr for Side {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self> {
        match name {
            "client" => Ok(Side::Client),
            "server" => Ok(Side::Server),
            other => Err(Error::UnknownSide(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelKeys {
    pub read_key: [u8; KEY_LEN],
    pub write_key: [u8; KEY_LEN],
}

/// Derives the read and write keys of one encrypted connection.
pub fn channel_keys(shared_secret: &[u8], channel: Channel, side: Side) -> Result<ChannelKeys> {
    check_key(shared_secret)?;
    let (salt, first, second) = match channel {
        Channel::Control => (
            "Control-Salt".to_owned(),
            "Control-Read-Encryption-Key",
            "Control-Write-Encryption-Key",
        ),
        Channel::Events => (
            "Events-Salt".to_owned(),
            "Events-Read-Encryption-Key",
            "Events-Write-Encryption-Key",
        ),
        Channel::Screen {
            stream_connection_id,
        } => (
            format!("DataStream-Salt{stream_connection_id}"),
            "DataStream-Input-Encryption-Key",
            "DataStream-Output-Encryption-Key",
        ),
    };
    let derive = |info: &str| -> Result<[u8; KEY_LEN]> {
        let mut key = [0; KEY_LEN];
        Hkdf::<Sha512>::new(Some(salt.as_bytes()), shared_secret)
            .expand(info.as_bytes(), &mut key)
            .map_err(|_| Error::OutOfRange("length"))?;
        Ok(key)
    };
    let (first, second) = (derive(first)?, derive(second)?);
    Ok(match side {
        Side::Client => ChannelKeys {
            read_key: first,
            write_key: second,
        },
        Side::Server => ChannelKeys {
            read_key: second,
            write_key: first,
        },
    })
}

/// Four zero bytes, then the counter as 8 bytes little-endian.
pub fn nonce(counter: u64) -> [u8; NONCE_LEN] {
    let mut out = [0; NONCE_LEN];
    out[4..].copy_from_slice(&counter.to_le_bytes());
    out
}

pub(crate) fn check_key(key: &[u8]) -> Result<&[u8; KEY_LEN]> {
    key.try_into().map_err(|_| Error::KeyLength(key.len()))
}

pub(crate) fn next_counter(counter: u64) -> Result<u64> {
    counter.checked_add(1).ok_or(Error::CounterExhausted)
}

/// Appends the ciphertext and tag of `plaintext` to `out`.
pub(crate) fn seal_into(
    key: &[u8; KEY_LEN],
    counter: u64,
    aad: &[u8],
    plaintext: &[u8],
    out: &mut Vec<u8>,
) -> Result<()> {
    let start = out.len();
    out.extend_from_slice(plaintext);
    let tag = ChaCha20Poly1305::new(Key::from_slice(key))
        .encrypt_in_place_detached(Nonce::from_slice(&nonce(counter)), aad, &mut out[start..])
        .map_err(|_| Error::OutOfRange("plaintext length"))?;
    out.extend_from_slice(&tag);
    Ok(())
}

/// Opens `sealed` (ciphertext then 16-byte tag).
pub(crate) fn open(
    key: &[u8; KEY_LEN],
    counter: u64,
    aad: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>> {
    let split = sealed
        .len()
        .checked_sub(TAG_LEN)
        .ok_or(Error::Authentication)?;
    let (ciphertext, tag) = sealed.split_at(split);
    let mut buffer = ciphertext.to_vec();
    ChaCha20Poly1305::new(Key::from_slice(key))
        .decrypt_in_place_detached(
            Nonce::from_slice(&nonce(counter)),
            aad,
            &mut buffer,
            Tag::from_slice(tag),
        )
        .map_err(|_| Error::Authentication)?;
    Ok(buffer)
}
