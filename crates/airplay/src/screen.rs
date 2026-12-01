//! The screen stream: 128-byte frame headers and encrypted video frames.

use crate::frames::Sealed;
use crate::keys::{TAG_LEN, check_key, next_counter, open, seal_into};
use crate::{Error, Result};

pub const HEADER_LEN: usize = 128;
pub const PARAM_SLOTS: usize = 15;
pub const PARAM_LEN: usize = 8;
/// Largest `body_size` a reader accepts.
pub const MAX_BODY_SIZE: u32 = 4 * 1024 * 1024;

/// Header flag bits.
pub mod flags {
    pub const SHOW_HUD: u16 = 1 << 0;
    pub const RESPECT_TIMESTAMPS: u16 = 1 << 1;
    pub const ENCRYPTED: u16 = 1 << 2;
    pub const USE_FORMAT_DESCRIPTION: u16 = 1 << 3;
    pub const CONFIG_UNKNOWN: u16 = 1 << 4;
    pub const SUSPENDED: u16 = 1 << 5;
    pub const CLEAR_SCREEN: u16 = 1 << 6;
    pub const INTERESTING_FRAME: u16 = 1 << 7;
    pub const NO_DISPLAY_SLEEP: u16 = 1 << 8;
}

/// `marker` value on the first video frame after a config frame.
pub const FIRST_FRAME_MARKER: u8 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opcode {
    VideoFrame,
    VideoConfig,
    KeepAlive,
    ForceKeyFrame,
    Ignore,
    KeepAliveWithBody,
    Other(u8),
}

impl From<u8> for Opcode {
    fn from(value: u8) -> Self {
        match value {
            0 => Opcode::VideoFrame,
            1 => Opcode::VideoConfig,
            2 => Opcode::KeepAlive,
            3 => Opcode::ForceKeyFrame,
            4 => Opcode::Ignore,
            5 => Opcode::KeepAliveWithBody,
            other => Opcode::Other(other),
        }
    }
}

impl From<Opcode> for u8 {
    fn from(opcode: Opcode) -> Self {
        match opcode {
            Opcode::VideoFrame => 0,
            Opcode::VideoConfig => 1,
            Opcode::KeepAlive => 2,
            Opcode::ForceKeyFrame => 3,
            Opcode::Ignore => 4,
            Opcode::KeepAliveWithBody => 5,
            Opcode::Other(value) => value,
        }
    }
}

impl Opcode {
    fn is_video_frame(self) -> bool {
        u8::from(self) == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenHeader {
    pub body_size: u32,
    pub opcode: Opcode,
    pub marker: u8,
    pub flags: u16,
    pub params: [[u8; PARAM_LEN]; PARAM_SLOTS],
}

impl ScreenHeader {
    /// A header with every other field zero.
    pub fn new(opcode: Opcode) -> Self {
        Self {
            body_size: 0,
            opcode,
            marker: 0,
            flags: 0,
            params: [[0; PARAM_LEN]; PARAM_SLOTS],
        }
    }

    /// Sets the leading param slots from `slots` (at most 15, each exactly
    /// 8 bytes) and zeroes the rest.
    pub fn with_params<P: AsRef<[u8]>>(mut self, slots: &[P]) -> Result<Self> {
        if slots.len() > PARAM_SLOTS {
            return Err(Error::TooManyParams(slots.len()));
        }
        self.params = [[0; PARAM_LEN]; PARAM_SLOTS];
        for (slot, value) in self.params.iter_mut().zip(slots) {
            let value = value.as_ref();
            *slot = value
                .try_into()
                .map_err(|_| Error::ParamSize(value.len()))?;
        }
        Ok(self)
    }
}

pub fn encode_screen_header(header: &ScreenHeader) -> [u8; HEADER_LEN] {
    let mut out = [0; HEADER_LEN];
    out[0..4].copy_from_slice(&header.body_size.to_le_bytes());
    out[4] = header.opcode.into();
    out[5] = header.marker;
    out[6..8].copy_from_slice(&header.flags.to_le_bytes());
    for (dest, param) in out[8..]
        .as_chunks_mut::<PARAM_LEN>()
        .0
        .iter_mut()
        .zip(&header.params)
    {
        *dest = *param;
    }
    out
}

/// Decodes exactly 128 bytes.
pub fn decode_screen_header(data: &[u8]) -> Result<ScreenHeader> {
    let data: &[u8; HEADER_LEN] = data
        .try_into()
        .map_err(|_| Error::OutOfRange("screen header length"))?;
    let mut params = [[0; PARAM_LEN]; PARAM_SLOTS];
    for (param, src) in params.iter_mut().zip(data[8..].as_chunks::<PARAM_LEN>().0) {
        *param = *src;
    }
    Ok(ScreenHeader {
        body_size: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
        opcode: data[4].into(),
        marker: data[5],
        flags: u16::from_le_bytes([data[6], data[7]]),
        params,
    })
}

/// Two IEEE 754 single-precision floats, little-endian.
pub fn encode_f32_pair(a: f32, b: f32) -> [u8; PARAM_LEN] {
    let mut out = [0; PARAM_LEN];
    out[..4].copy_from_slice(&a.to_le_bytes());
    out[4..].copy_from_slice(&b.to_le_bytes());
    out
}

pub fn decode_f32_pair(data: &[u8]) -> Result<(f32, f32)> {
    let data: &[u8; PARAM_LEN] = data.try_into().map_err(|_| Error::ParamSize(data.len()))?;
    Ok((
        f32::from_le_bytes([data[0], data[1], data[2], data[3]]),
        f32::from_le_bytes([data[4], data[5], data[6], data[7]]),
    ))
}

/// Builds one screen frame. Video frames are encrypted with the header as
/// additional data and use one counter; every other opcode goes in the
/// clear. The header's `body_size` is replaced.
pub fn seal_screen_frame(
    key: &[u8],
    counter: u64,
    header: &ScreenHeader,
    payload: &[u8],
) -> Result<Sealed> {
    let key = check_key(key)?;
    let encrypted = header.opcode.is_video_frame();
    let body_len = payload.len() + if encrypted { TAG_LEN } else { 0 };
    let mut header = header.clone();
    header.body_size = u32::try_from(body_len).map_err(|_| Error::OutOfRange("payload length"))?;
    let encoded = encode_screen_header(&header);

    let mut data = Vec::with_capacity(HEADER_LEN + body_len);
    data.extend_from_slice(&encoded);
    if encrypted {
        seal_into(key, counter, &encoded, payload, &mut data)?;
        Ok(Sealed {
            data,
            counter: next_counter(counter)?,
        })
    } else {
        data.extend_from_slice(payload);
        Ok(Sealed { data, counter })
    }
}

/// One complete frame read from the start of the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFrame<'a> {
    /// As on the wire, including `body_size`.
    pub header: ScreenHeader,
    /// The body, decrypted for video frames.
    pub payload: Vec<u8>,
    /// The next counter.
    pub counter: u64,
    /// The bytes after this frame.
    pub rest: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenRead<'a> {
    /// Not enough bytes yet; the input and counter are unchanged.
    Incomplete,
    Complete(ScreenFrame<'a>),
}

/// Reads one frame from the start of `data`.
pub fn open_screen_frame<'a>(key: &[u8], counter: u64, data: &'a [u8]) -> Result<ScreenRead<'a>> {
    let key = check_key(key)?;
    let Some(header_bytes) = data.get(..HEADER_LEN) else {
        return Ok(ScreenRead::Incomplete);
    };
    let header = decode_screen_header(header_bytes)?;
    if header.body_size > MAX_BODY_SIZE {
        return Err(Error::BodyTooLarge(header.body_size));
    }
    let encrypted = header.opcode.is_video_frame();
    if encrypted && (header.body_size as usize) < TAG_LEN {
        return Err(Error::VideoBodyTooShort(header.body_size));
    }
    let end = HEADER_LEN + header.body_size as usize;
    let Some(body) = data.get(HEADER_LEN..end) else {
        return Ok(ScreenRead::Incomplete);
    };
    let (payload, counter) = if encrypted {
        (
            open(key, counter, header_bytes, body)?,
            next_counter(counter)?,
        )
    } else {
        (body.to_vec(), counter)
    };
    Ok(ScreenRead::Complete(ScreenFrame {
        header,
        payload,
        counter,
        rest: &data[end..],
    }))
}
