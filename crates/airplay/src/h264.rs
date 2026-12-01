//! H.264 conversions between Annex B, AVCC and the decoder configuration
//! record.

use crate::{Error, Result};

const START_CODE: [u8; 3] = [0, 0, 1];
const MAX_SPS: usize = 31;
const MAX_PPS: usize = 255;

/// The NAL units of an Annex B stream, without start codes or trailing
/// zero bytes.
pub fn split_annexb(data: &[u8]) -> Result<Vec<&[u8]>> {
    let zeros = data.iter().take_while(|&&b| b == 0).count();
    if zeros == data.len() {
        return Ok(Vec::new());
    }
    if zeros < 2 || data[zeros] != 1 {
        return Err(Error::NoStartCode);
    }
    let mut nals = Vec::new();
    let mut rest = &data[zeros + 1..];
    loop {
        let next = rest.windows(START_CODE.len()).position(|w| w == START_CODE);
        let unit = &rest[..next.unwrap_or(rest.len())];
        let kept = unit.len() - unit.iter().rev().take_while(|&&b| b == 0).count();
        if kept > 0 {
            nals.push(&unit[..kept]);
        }
        match next {
            Some(at) => rest = &rest[at + START_CODE.len()..],
            None => return Ok(nals),
        }
    }
}

/// Each NAL unit prefixed with its length as 4 bytes big-endian.
pub fn join_avcc<N: AsRef<[u8]>>(nals: &[N]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for nal in nals {
        let nal = nal.as_ref();
        if nal.is_empty() {
            return Err(Error::EmptyNal);
        }
        let len = u32::try_from(nal.len()).map_err(|_| Error::NalTooLong(nal.len()))?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(nal);
    }
    Ok(out)
}

/// The inverse of [`join_avcc`].
pub fn split_avcc(data: &[u8]) -> Result<Vec<&[u8]>> {
    let mut nals = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let (len, tail) = rest
            .split_first_chunk::<4>()
            .ok_or(Error::Truncated("NAL length"))?;
        let len = u32::from_be_bytes(*len) as usize;
        if len == 0 {
            return Err(Error::ZeroLength);
        }
        if tail.len() < len {
            return Err(Error::Truncated("NAL unit"));
        }
        let (nal, tail) = tail.split_at(len);
        nals.push(nal);
        rest = tail;
    }
    Ok(nals)
}

/// Builds the AVC decoder configuration record (ISO/IEC 14496-15) with
/// 4-byte NAL lengths.
pub fn avc_config<S: AsRef<[u8]>, P: AsRef<[u8]>>(sps: &[S], pps: &[P]) -> Result<Vec<u8>> {
    let first = sps.first().ok_or(Error::NoSps)?.as_ref();
    if sps.len() > MAX_SPS {
        return Err(Error::TooManySps(sps.len()));
    }
    if pps.len() > MAX_PPS {
        return Err(Error::TooManyPps(pps.len()));
    }
    if first.len() < 4 {
        return Err(Error::SpsTooShort(first.len()));
    }
    let mut out = vec![
        1,
        first[1],
        first[2],
        first[3],
        0xff,
        0xe0 | sps.len() as u8,
    ];
    push_units(&mut out, sps.iter().map(AsRef::as_ref))?;
    out.push(pps.len() as u8);
    push_units(&mut out, pps.iter().map(AsRef::as_ref))?;
    Ok(out)
}

fn push_units<'a>(out: &mut Vec<u8>, units: impl Iterator<Item = &'a [u8]>) -> Result<()> {
    for unit in units {
        if unit.is_empty() {
            return Err(Error::EmptyNal);
        }
        let len = u16::try_from(unit.len()).map_err(|_| Error::NalTooLong(unit.len()))?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(unit);
    }
    Ok(())
}

/// A parsed AVC decoder configuration record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvcConfig {
    pub profile: u8,
    pub compatibility: u8,
    pub level: u8,
    /// Bytes per NAL length in the stream, 1 to 4.
    pub length_size: u8,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

/// Parses a configuration record; bytes after the last PPS are ignored.
pub fn parse_avc_config(data: &[u8]) -> Result<AvcConfig> {
    if data.len() < 7 {
        return Err(Error::Truncated("configuration record"));
    }
    if data[0] != 1 {
        return Err(Error::UnsupportedVersion(data[0]));
    }
    let mut reader = Reader(&data[5..]);
    let sps_count = reader.byte()? & 0x1f;
    let sps = reader.units(sps_count)?;
    let pps_count = reader.byte()?;
    let pps = reader.units(pps_count)?;
    Ok(AvcConfig {
        profile: data[1],
        compatibility: data[2],
        level: data[3],
        length_size: (data[4] & 0x03) + 1,
        sps,
        pps,
    })
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8> {
        let (&b, rest) = self
            .0
            .split_first()
            .ok_or(Error::Truncated("configuration record"))?;
        self.0 = rest;
        Ok(b)
    }

    fn units(&mut self, count: u8) -> Result<Vec<Vec<u8>>> {
        (0..count)
            .map(|_| {
                let (len, rest) = self
                    .0
                    .split_first_chunk::<2>()
                    .ok_or(Error::Truncated("configuration record"))?;
                let len = usize::from(u16::from_be_bytes(*len));
                if rest.len() < len {
                    return Err(Error::Truncated("configuration record"));
                }
                let (unit, rest) = rest.split_at(len);
                self.0 = rest;
                Ok(unit.to_vec())
            })
            .collect()
    }
}
