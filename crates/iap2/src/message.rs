use crate::Error;

/// Start of every control session message.
pub const MESSAGE_START: [u8; 2] = [0x40, 0x40];
/// Length of a message header.
pub const MESSAGE_HEADER_LEN: usize = 6;
/// Length of a parameter header.
pub const PARAM_HEADER_LEN: usize = 4;
/// Largest parameter data, so the parameter length fits 16 bits.
pub const MAX_PARAM_DATA_LEN: usize = 65531;
const MAX_LEN: usize = u16::MAX as usize;

/// One message parameter. Its data is raw bytes; see the value functions
/// for decoding it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Param {
    pub id: u16,
    pub data: Vec<u8>,
}

impl Param {
    pub fn new(id: u16, data: impl Into<Vec<u8>>) -> Self {
        Param {
            id,
            data: data.into(),
        }
    }
}

/// One control session message. Parameters keep wire order and may repeat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub id: u16,
    pub params: Vec<Param>,
}

fn encode_params(params: &[Param], out: &mut Vec<u8>) -> Result<(), Error> {
    for param in params {
        let n = param.data.len();
        if n > MAX_PARAM_DATA_LEN {
            return Err(Error::ParamTooLong(n));
        }
        out.extend_from_slice(&((PARAM_HEADER_LEN + n) as u16).to_be_bytes());
        out.extend_from_slice(&param.id.to_be_bytes());
        out.extend_from_slice(&param.data);
    }
    Ok(())
}

/// Encodes one message.
pub fn encode_message(message: &Message) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    out.extend_from_slice(&MESSAGE_START);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&message.id.to_be_bytes());
    encode_params(&message.params, &mut out)?;
    if out.len() > MAX_LEN {
        return Err(Error::MessageTooLong(out.len()));
    }
    let length = (out.len() as u16).to_be_bytes();
    out[2..4].copy_from_slice(&length);
    Ok(out)
}

fn decode_params(mut data: &[u8]) -> Result<Vec<Param>, Error> {
    let mut params = Vec::new();
    while !data.is_empty() {
        if data.len() < PARAM_HEADER_LEN {
            return Err(Error::TooShort {
                what: "parameter header",
                needed: PARAM_HEADER_LEN,
                got: data.len(),
            });
        }
        let length = usize::from(u16::from_be_bytes([data[0], data[1]]));
        if length < PARAM_HEADER_LEN || length > data.len() {
            return Err(Error::InvalidParamLength {
                length,
                available: data.len(),
            });
        }
        params.push(Param {
            id: u16::from_be_bytes([data[2], data[3]]),
            data: data[PARAM_HEADER_LEN..length].to_vec(),
        });
        data = &data[length..];
    }
    Ok(params)
}

/// Decodes a payload holding one or more messages back to back.
pub fn decode_messages(mut data: &[u8]) -> Result<Vec<Message>, Error> {
    if data.is_empty() {
        return Err(Error::Empty("message payload"));
    }
    let mut messages = Vec::new();
    while !data.is_empty() {
        if data.len() < MESSAGE_HEADER_LEN {
            return Err(Error::TooShort {
                what: "message header",
                needed: MESSAGE_HEADER_LEN,
                got: data.len(),
            });
        }
        if data[..2] != MESSAGE_START {
            return Err(Error::BadStart("message"));
        }
        let length = usize::from(u16::from_be_bytes([data[2], data[3]]));
        if length < MESSAGE_HEADER_LEN || length > data.len() {
            return Err(Error::InvalidMessageLength {
                length,
                available: data.len(),
            });
        }
        messages.push(Message {
            id: u16::from_be_bytes([data[4], data[5]]),
            params: decode_params(&data[MESSAGE_HEADER_LEN..length])?,
        });
        data = &data[length..];
    }
    Ok(messages)
}

/// Encodes a group: parameters laid out as in a message, without a message
/// header. An empty list gives empty bytes.
pub fn encode_group(params: &[Param]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    encode_params(params, &mut out)?;
    Ok(out)
}

/// Decodes a group. Succeeding does not prove the data was meant as a group.
pub fn decode_group(data: &[u8]) -> Result<Vec<Param>, Error> {
    if data.is_empty() {
        return Err(Error::Empty("group"));
    }
    decode_params(data)
}
