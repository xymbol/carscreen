use crate::Error;

const FIXED_LEN: usize = 10;
const SESSION_LEN: usize = 3;

/// One session entry in the SYN parameters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Session {
    /// Used as `session_id` in packets. Chosen by the head unit.
    pub id: u8,
    /// 0 control, 1 file transfer, 2 external accessory; other values are kept.
    pub kind: u8,
    pub version: u8,
}

impl Session {
    pub const CONTROL: u8 = 0;
    pub const FILE_TRANSFER: u8 = 1;
    pub const EXTERNAL_ACCESSORY: u8 = 2;
}

/// Link synchronization parameters, the payload of a `syn` packet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SynParams {
    pub version: u8,
    pub max_outstanding: u8,
    pub max_packet_length: u16,
    pub retransmit_timeout_ms: u16,
    pub cumulative_ack_timeout_ms: u16,
    pub max_retransmissions: u8,
    /// 0 means no limit.
    pub max_cumulative_acks: u8,
    pub sessions: Vec<Session>,
}

/// Encodes SYN parameters. Field ranges are enforced by the field types.
pub fn encode_syn(params: &SynParams) -> Vec<u8> {
    let mut out = Vec::with_capacity(FIXED_LEN + SESSION_LEN * params.sessions.len());
    out.push(params.version);
    out.push(params.max_outstanding);
    out.extend_from_slice(&params.max_packet_length.to_be_bytes());
    out.extend_from_slice(&params.retransmit_timeout_ms.to_be_bytes());
    out.extend_from_slice(&params.cumulative_ack_timeout_ms.to_be_bytes());
    out.push(params.max_retransmissions);
    out.push(params.max_cumulative_acks);
    for session in &params.sessions {
        out.extend_from_slice(&[session.id, session.kind, session.version]);
    }
    out
}

/// Decodes SYN parameters.
pub fn decode_syn(data: &[u8]) -> Result<SynParams, Error> {
    if data.len() < FIXED_LEN {
        return Err(Error::TooShort {
            what: "SYN parameters",
            needed: FIXED_LEN,
            got: data.len(),
        });
    }
    let (entries, partial) = data[FIXED_LEN..].as_chunks::<SESSION_LEN>();
    if !partial.is_empty() {
        return Err(Error::PartialSession(partial.len()));
    }
    let u16_at = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
    Ok(SynParams {
        version: data[0],
        max_outstanding: data[1],
        max_packet_length: u16_at(2),
        retransmit_timeout_ms: u16_at(4),
        cumulative_ack_timeout_ms: u16_at(6),
        max_retransmissions: data[8],
        max_cumulative_acks: data[9],
        sessions: entries
            .iter()
            .map(|&[id, kind, version]| Session { id, kind, version })
            .collect(),
    })
}
