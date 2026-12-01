use std::fmt;
use std::str::FromStr;

use crate::Error;

/// Start of every iAP2 link packet.
pub const PACKET_START: [u8; 2] = [0xff, 0x5a];
/// The iAP1 "switch to iAP2" request a head unit sends before the link starts.
pub const DETECT: [u8; 6] = [0xff, 0x55, 0x02, 0x00, 0xee, 0x10];
/// Length of a packet header, header checksum included.
pub const HEADER_LEN: usize = 9;
/// Largest payload a packet can carry.
pub const MAX_PAYLOAD_LEN: usize = 65525;

/// The iAP2 checksum: the two's complement of the byte sum, modulo 256.
pub fn checksum(data: &[u8]) -> u8 {
    data.iter()
        .fold(0u8, |sum, &byte| sum.wrapping_add(byte))
        .wrapping_neg()
}

/// One control byte flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flag {
    Syn,
    Ack,
    Eak,
    Rst,
    Sleep,
}

impl Flag {
    /// Every flag, in table order.
    pub const ALL: [Flag; 5] = [Flag::Syn, Flag::Ack, Flag::Eak, Flag::Rst, Flag::Sleep];

    pub const fn mask(self) -> u8 {
        match self {
            Flag::Syn => 0x80,
            Flag::Ack => 0x40,
            Flag::Eak => 0x20,
            Flag::Rst => 0x10,
            Flag::Sleep => 0x08,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Flag::Syn => "syn",
            Flag::Ack => "ack",
            Flag::Eak => "eak",
            Flag::Rst => "rst",
            Flag::Sleep => "sleep",
        }
    }
}

impl FromStr for Flag {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        Flag::ALL
            .into_iter()
            .find(|flag| flag.name() == name)
            .ok_or_else(|| Error::UnknownFlag(name.to_owned()))
    }
}

impl fmt::Display for Flag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A set of control flags. Reserved bits are never stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Flags(u8);

impl Flags {
    pub const fn empty() -> Self {
        Flags(0)
    }

    /// Builds a set from a control byte, dropping the reserved bits.
    pub const fn from_byte(byte: u8) -> Self {
        Flags(byte & 0xf8)
    }

    /// Builds a set from flag names in any order; duplicates count once.
    pub fn from_names<I, S>(names: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        names.into_iter().try_fold(Flags::empty(), |flags, name| {
            Ok(flags.with(name.as_ref().parse()?))
        })
    }

    /// The control byte, reserved bits 0.
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn with(self, flag: Flag) -> Self {
        Flags(self.0 | flag.mask())
    }

    pub const fn contains(self, flag: Flag) -> bool {
        self.0 & flag.mask() != 0
    }

    /// The set flags, in table order.
    pub fn iter(self) -> impl Iterator<Item = Flag> {
        Flag::ALL
            .into_iter()
            .filter(move |&flag| self.contains(flag))
    }

    /// The set flag names, in table order.
    pub fn names(self) -> Vec<&'static str> {
        self.iter().map(Flag::name).collect()
    }
}

impl FromIterator<Flag> for Flags {
    fn from_iter<I: IntoIterator<Item = Flag>>(iter: I) -> Self {
        iter.into_iter().fold(Flags::empty(), Flags::with)
    }
}

/// One iAP2 link packet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Packet {
    pub control: Flags,
    pub seq: u8,
    pub ack: u8,
    pub session_id: u8,
    pub payload: Vec<u8>,
}

/// Encodes a packet: header, header checksum, then the payload and its
/// checksum when the payload is not empty.
pub fn encode_packet(packet: &Packet) -> Result<Vec<u8>, Error> {
    let n = packet.payload.len();
    if n > MAX_PAYLOAD_LEN {
        return Err(Error::PayloadTooLong(n));
    }
    let length = if n == 0 {
        HEADER_LEN
    } else {
        HEADER_LEN + n + 1
    };
    let mut out = Vec::with_capacity(length);
    out.extend_from_slice(&PACKET_START);
    // Fits: length is at most 9 + 65525 + 1 = 65535.
    out.extend_from_slice(&(length as u16).to_be_bytes());
    out.extend_from_slice(&[
        packet.control.bits(),
        packet.seq,
        packet.ack,
        packet.session_id,
    ]);
    out.push(checksum(&out));
    if n > 0 {
        out.extend_from_slice(&packet.payload);
        out.push(checksum(&packet.payload));
    }
    Ok(out)
}

/// Checks a complete 9-byte header and returns the packet length it declares.
fn check_header(header: &[u8]) -> Result<usize, Error> {
    let expected = checksum(&header[..8]);
    if header[8] != expected {
        return Err(Error::HeaderChecksum {
            expected,
            got: header[8],
        });
    }
    let length = u16::from_be_bytes([header[2], header[3]]);
    if length < 9 || length == 10 {
        return Err(Error::InvalidPacketLength(length));
    }
    Ok(usize::from(length))
}

/// Builds a packet from bytes whose header and length are already checked.
fn packet_from_checked(data: &[u8]) -> Result<Packet, Error> {
    let payload = if data.len() > HEADER_LEN {
        let payload = &data[HEADER_LEN..data.len() - 1];
        let expected = checksum(payload);
        let got = data[data.len() - 1];
        if got != expected {
            return Err(Error::PayloadChecksum { expected, got });
        }
        payload.to_vec()
    } else {
        Vec::new()
    };
    Ok(Packet {
        control: Flags::from_byte(data[4]),
        seq: data[5],
        ack: data[6],
        session_id: data[7],
        payload,
    })
}

/// Decodes exactly one complete packet.
pub fn decode_packet(data: &[u8]) -> Result<Packet, Error> {
    if data.len() < HEADER_LEN {
        return Err(Error::TooShort {
            what: "packet",
            needed: HEADER_LEN,
            got: data.len(),
        });
    }
    if data[..2] != PACKET_START {
        return Err(Error::BadStart("packet"));
    }
    let length = check_header(&data[..HEADER_LEN])?;
    if data.len() != length {
        return Err(Error::LengthMismatch {
            expected: length,
            got: data.len(),
        });
    }
    packet_from_checked(data)
}

/// One frame found by [`split_stream`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// The detect sequence, [`DETECT`].
    Detect,
    Packet(Packet),
}

/// The result of [`split_stream`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Split {
    pub frames: Vec<Frame>,
    /// Bytes discarded as garbage.
    pub skipped: usize,
    /// The unconsumed tail, to prepend to the next bytes received.
    pub rest: Vec<u8>,
}

/// Splits bytes received from the transport into detect frames and packets.
///
/// Any error fails the whole call; no frames are returned.
pub fn split_stream(data: &[u8]) -> Result<Split, Error> {
    let mut frames = Vec::new();
    let mut skipped = 0;
    let mut buf = data;

    loop {
        let start = buf
            .windows(2)
            .position(|w| w[0] == 0xff && (w[1] == 0x5a || w[1] == 0x55));
        let Some(p) = start else {
            let keep = usize::from(buf.last() == Some(&0xff));
            skipped += buf.len() - keep;
            buf = &buf[buf.len() - keep..];
            break;
        };
        skipped += p;
        buf = &buf[p..];

        if buf[1] == 0x55 {
            if buf.len() < DETECT.len() {
                if DETECT.starts_with(buf) {
                    break;
                }
                return Err(Error::BadDetect);
            }
            if buf[..DETECT.len()] != DETECT {
                return Err(Error::BadDetect);
            }
            frames.push(Frame::Detect);
            buf = &buf[DETECT.len()..];
            continue;
        }

        if buf.len() < HEADER_LEN {
            break;
        }
        let length = check_header(&buf[..HEADER_LEN])?;
        if buf.len() < length {
            break;
        }
        frames.push(Frame::Packet(packet_from_checked(&buf[..length])?));
        buf = &buf[length..];
    }

    Ok(Split {
        frames,
        skipped,
        rest: buf.to_vec(),
    })
}
