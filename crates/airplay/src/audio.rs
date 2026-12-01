//! Audio packets (encrypted RTP over UDP) and the audio format bits.

use crate::keys::{TAG_LEN, check_key, next_counter, open, seal_into};
use crate::{Error, Result};

pub const RTP_HEADER_LEN: usize = 12;
/// Largest datagram either side accepts.
pub const MAX_AUDIO_PACKET: usize = 1500;
/// Bytes around the payload: header, tag and the trailing counter.
pub const AUDIO_OVERHEAD: usize = RTP_HEADER_LEN + TAG_LEN + 8;
pub const MAX_AUDIO_PAYLOAD: usize = MAX_AUDIO_PACKET - AUDIO_OVERHEAD;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RtpHeader {
    pub payload_type: u8,
    pub marker: bool,
    pub seq: u16,
    pub timestamp: u32,
    pub ssrc: u32,
}

impl RtpHeader {
    pub fn encode(&self) -> Result<[u8; RTP_HEADER_LEN]> {
        if self.payload_type > 127 {
            return Err(Error::OutOfRange("payload_type"));
        }
        let mut out = [0; RTP_HEADER_LEN];
        out[0] = 0x80;
        out[1] = self.payload_type | if self.marker { 0x80 } else { 0 };
        out[2..4].copy_from_slice(&self.seq.to_be_bytes());
        out[4..8].copy_from_slice(&self.timestamp.to_be_bytes());
        out[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
        Ok(out)
    }

    fn decode(data: &[u8; RTP_HEADER_LEN]) -> Self {
        Self {
            payload_type: data[1] & 0x7f,
            marker: data[1] & 0x80 != 0,
            seq: u16::from_be_bytes([data[2], data[3]]),
            timestamp: u32::from_be_bytes([data[4], data[5], data[6], data[7]]),
            ssrc: u32::from_be_bytes([data[8], data[9], data[10], data[11]]),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedAudio {
    pub data: Vec<u8>,
    /// The counter for the next packet.
    pub counter: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedAudio {
    pub header: RtpHeader,
    pub payload: Vec<u8>,
    /// The counter carried in the packet.
    pub counter: u64,
}

/// Builds one datagram: clear header, ciphertext, tag, counter
/// little-endian. The timestamp and SSRC are the additional data.
pub fn seal_audio_packet(
    key: &[u8],
    counter: u64,
    header: &RtpHeader,
    payload: &[u8],
) -> Result<SealedAudio> {
    let key = check_key(key)?;
    let encoded = header.encode()?;
    if payload.is_empty() {
        return Err(Error::OutOfRange("payload length"));
    }
    if payload.len() > MAX_AUDIO_PAYLOAD {
        return Err(Error::OutOfRange("packet length"));
    }
    let mut data = Vec::with_capacity(AUDIO_OVERHEAD + payload.len());
    data.extend_from_slice(&encoded);
    seal_into(key, counter, &encoded[4..], payload, &mut data)?;
    data.extend_from_slice(&counter.to_le_bytes());
    Ok(SealedAudio {
        data,
        counter: next_counter(counter)?,
    })
}

pub fn open_audio_packet(key: &[u8], data: &[u8]) -> Result<OpenedAudio> {
    let key = check_key(key)?;
    if data.len() <= AUDIO_OVERHEAD {
        return Err(Error::Truncated("audio packet"));
    }
    if data.len() > MAX_AUDIO_PACKET {
        return Err(Error::OutOfRange("packet length"));
    }
    let header_bytes: &[u8; RTP_HEADER_LEN] = data[..RTP_HEADER_LEN].try_into().expect("12 bytes");
    if header_bytes[0] >> 6 != 2 {
        return Err(Error::UnsupportedVersion(header_bytes[0] >> 6));
    }
    let (sealed, tail) = data[RTP_HEADER_LEN..].split_at(data.len() - RTP_HEADER_LEN - 8);
    let counter = u64::from_le_bytes(tail.try_into().expect("8 bytes"));
    let payload = open(key, counter, &header_bytes[4..], sealed)?;
    Ok(OpenedAudio {
        header: RtpHeader::decode(header_bytes),
        payload,
        counter,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Pcm,
    Alac,
    AacLc,
    AacEld,
    Opus,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::Pcm => "pcm",
            Codec::Alac => "alac",
            Codec::AacLc => "aac-lc",
            Codec::AacEld => "aac-eld",
            Codec::Opus => "opus",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub codec: Codec,
    pub sample_rate: u32,
    /// None for the compressed codecs other than ALAC.
    pub bits: Option<u8>,
    pub channels: u8,
}

/// The format named by bit `bit` of an `audioFormats` mask, if any.
pub fn audio_format_bit(bit: u32) -> Option<AudioFormat> {
    use Codec::*;
    let (codec, sample_rate, bits, channels) = match bit {
        2..=17 => {
            let pair = (bit - 2) / 2;
            let (rate, bits) = [
                (8000, 16),
                (16000, 16),
                (24000, 16),
                (32000, 16),
                (44100, 16),
                (44100, 24),
                (48000, 16),
                (48000, 24),
            ][pair as usize];
            (Pcm, rate, Some(bits), if bit.is_multiple_of(2) { 1 } else { 2 })
        }
        18 => (Alac, 44100, Some(16), 2),
        19 => (Alac, 44100, Some(24), 2),
        20 => (Alac, 48000, Some(16), 2),
        21 => (Alac, 48000, Some(24), 2),
        22 => (AacLc, 44100, None, 2),
        23 => (AacLc, 48000, None, 2),
        24 => (AacEld, 44100, None, 2),
        25 => (AacEld, 48000, None, 2),
        26 => (AacEld, 16000, None, 1),
        27 => (AacEld, 24000, None, 1),
        28 => (Opus, 16000, None, 1),
        29 => (Opus, 24000, None, 1),
        30 => (Opus, 48000, None, 1),
        31 => (AacEld, 44100, None, 1),
        32 => (AacEld, 48000, None, 1),
        _ => return None,
    };
    Some(AudioFormat {
        codec,
        sample_rate,
        bits,
        channels,
    })
}

/// The format of a mask with exactly one bit set.
pub fn audio_format(value: u64) -> Result<AudioFormat> {
    if value.count_ones() != 1 {
        return Err(Error::OutOfRange("audio format mask"));
    }
    audio_format_bit(value.trailing_zeros()).ok_or(Error::OutOfRange("audio format bit"))
}
