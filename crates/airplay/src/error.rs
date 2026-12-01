use std::fmt;

/// Every way a call in this crate can fail.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A key that is not exactly 32 bytes.
    KeyLength(usize),
    /// A numeric argument outside its allowed range; names the argument.
    OutOfRange(&'static str),
    /// Input ended in the middle of something; names what was being read.
    Truncated(&'static str),
    UnknownChannel(String),
    UnknownSide(String),
    /// The screen channel needs a stream connection id.
    MissingStreamId,
    /// The next counter would not fit in 64 bits.
    CounterExhausted,
    /// A ChaCha20-Poly1305 tag did not verify.
    Authentication,
    TooManyParams(usize),
    ParamSize(usize),
    BodyTooLarge(u32),
    VideoBodyTooShort(u32),
    /// An Annex B stream that does not begin with a start code.
    NoStartCode,
    EmptyNal,
    /// An AVCC length field of zero.
    ZeroLength,
    NoSps,
    TooManySps(usize),
    TooManyPps(usize),
    SpsTooShort(usize),
    NalTooLong(usize),
    UnsupportedVersion(u8),
    /// A HID end collection with no collection open.
    UnbalancedCollection,
    /// A HID pop with nothing pushed.
    PopWithoutPush,
    /// A HID descriptor that declares more input fields than this crate accepts.
    TooManyFields,
    ReportTooShort,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::KeyLength(n) => write!(f, "key is {n} bytes, expected 32"),
            Error::OutOfRange(what) => write!(f, "{what} is out of range"),
            Error::Truncated(what) => write!(f, "truncated {what}"),
            Error::UnknownChannel(name) => write!(f, "unknown channel {name:?}"),
            Error::UnknownSide(name) => write!(f, "unknown side {name:?}"),
            Error::MissingStreamId => write!(f, "screen channel needs a stream connection id"),
            Error::CounterExhausted => write!(f, "nonce counter exhausted"),
            Error::Authentication => write!(f, "authentication tag does not verify"),
            Error::TooManyParams(n) => write!(f, "{n} params, at most 15 allowed"),
            Error::ParamSize(n) => write!(f, "param is {n} bytes, expected 8"),
            Error::BodyTooLarge(n) => write!(f, "body size {n} is above 4 MiB"),
            Error::VideoBodyTooShort(n) => {
                write!(f, "video frame body of {n} bytes is shorter than a tag")
            }
            Error::NoStartCode => write!(f, "stream does not begin with a start code"),
            Error::EmptyNal => write!(f, "empty NAL unit"),
            Error::ZeroLength => write!(f, "NAL unit length of zero"),
            Error::NoSps => write!(f, "no SPS"),
            Error::TooManySps(n) => write!(f, "{n} SPS, at most 31 allowed"),
            Error::TooManyPps(n) => write!(f, "{n} PPS, at most 255 allowed"),
            Error::SpsTooShort(n) => write!(f, "first SPS is {n} bytes, needs at least 4"),
            Error::NalTooLong(n) => write!(f, "NAL unit of {n} bytes does not fit its length"),
            Error::UnsupportedVersion(v) => write!(f, "configuration version {v}, expected 1"),
            Error::UnbalancedCollection => write!(f, "end collection with no collection open"),
            Error::PopWithoutPush => write!(f, "pop with nothing pushed"),
            Error::TooManyFields => write!(f, "descriptor declares too many input fields"),
            Error::ReportTooShort => write!(f, "report is too short for the field"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
