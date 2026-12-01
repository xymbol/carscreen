use std::fmt;

/// Everything that can go wrong while encoding or decoding iAP2 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// An integer does not fit the field it is meant for.
    OutOfRange { field: &'static str, value: i128 },
    /// A control flag name that is not one of `syn`, `ack`, `eak`, `rst`, `sleep`.
    UnknownFlag(String),
    /// A packet payload longer than [`crate::MAX_PAYLOAD_LEN`].
    PayloadTooLong(usize),
    /// Fewer bytes than the structure needs.
    TooShort {
        what: &'static str,
        needed: usize,
        got: usize,
    },
    /// The data does not start with the expected marker bytes.
    BadStart(&'static str),
    /// The packet header checksum does not match.
    HeaderChecksum { expected: u8, got: u8 },
    /// The packet payload checksum does not match.
    PayloadChecksum { expected: u8, got: u8 },
    /// A packet length field below 9 or exactly 10.
    InvalidPacketLength(u16),
    /// The data is not exactly as long as the packet's length field says.
    LengthMismatch { expected: usize, got: usize },
    /// Bytes starting `ff 55` that are not the detect sequence.
    BadDetect,
    /// SYN session entries that are not a whole number of 3-byte entries.
    PartialSession(usize),
    /// Empty input where at least one item is required.
    Empty(&'static str),
    /// Parameter data longer than [`crate::MAX_PARAM_DATA_LEN`].
    ParamTooLong(usize),
    /// A message whose encoded length would exceed 65535 bytes.
    MessageTooLong(usize),
    /// A message length field below 6 or past the end of the data.
    InvalidMessageLength { length: usize, available: usize },
    /// A parameter length field below 4 or past the end of its container.
    InvalidParamLength { length: usize, available: usize },
    /// A string value that is not valid UTF-8.
    InvalidUtf8,
    /// An integer size other than 1, 2, 4 or 8 bytes.
    InvalidUintSize(usize),
    /// A packed 16-bit list with an odd number of bytes.
    OddLength(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange { field, value } => write!(f, "{field} value {value} is out of range"),
            Self::UnknownFlag(name) => write!(f, "unknown control flag {name:?}"),
            Self::PayloadTooLong(len) => write!(f, "payload of {len} bytes is too long"),
            Self::TooShort { what, needed, got } => {
                write!(f, "{what} needs {needed} bytes, got {got}")
            }
            Self::BadStart(what) => write!(f, "{what} has the wrong start bytes"),
            Self::HeaderChecksum { expected, got } => {
                write!(f, "header checksum {got:#04x}, expected {expected:#04x}")
            }
            Self::PayloadChecksum { expected, got } => {
                write!(f, "payload checksum {got:#04x}, expected {expected:#04x}")
            }
            Self::InvalidPacketLength(len) => write!(f, "invalid packet length field {len}"),
            Self::LengthMismatch { expected, got } => {
                write!(f, "packet length field says {expected} bytes, got {got}")
            }
            Self::BadDetect => write!(f, "bytes starting ff 55 are not the detect sequence"),
            Self::PartialSession(extra) => {
                write!(f, "{extra} trailing bytes do not form a session entry")
            }
            Self::Empty(what) => write!(f, "{what} is empty"),
            Self::ParamTooLong(len) => write!(f, "parameter data of {len} bytes is too long"),
            Self::MessageTooLong(len) => write!(f, "message of {len} bytes is too long"),
            Self::InvalidMessageLength { length, available } => {
                write!(
                    f,
                    "message length {length} invalid with {available} bytes left"
                )
            }
            Self::InvalidParamLength { length, available } => {
                write!(
                    f,
                    "parameter length {length} invalid with {available} bytes left"
                )
            }
            Self::InvalidUtf8 => write!(f, "string is not valid UTF-8"),
            Self::InvalidUintSize(size) => write!(f, "integer size {size} is not 1, 2, 4 or 8"),
            Self::OddLength(len) => write!(f, "16-bit list has an odd length {len}"),
        }
    }
}

impl std::error::Error for Error {}

/// Converts a wide integer into a field type, failing with
/// [`Error::OutOfRange`] when it does not fit (including negative values for
/// unsigned fields).
///
/// Useful when field values come from an untyped source such as a config
/// file or a test vector.
pub fn checked_int<T: TryFrom<i128>>(field: &'static str, value: i128) -> Result<T, Error> {
    T::try_from(value).map_err(|_| Error::OutOfRange { field, value })
}
