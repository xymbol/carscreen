//! iAP2 link and control message byte formats: the checksum, link packets
//! and stream splitting, link synchronization parameters, control session
//! messages and the value encodings used inside their parameters.
//!
//! Byte formats only: no timers, retransmission or acknowledgement
//! bookkeeping. Written clean room from `libs/iap2/SPEC.md`.

mod error;
mod link;
mod message;
mod syn;
mod value;

pub use error::{Error, checked_int};
pub use link::{
    DETECT, Flag, Flags, Frame, HEADER_LEN, MAX_PAYLOAD_LEN, PACKET_START, Packet, Split, checksum,
    decode_packet, encode_packet, split_stream,
};
pub use message::{
    MAX_PARAM_DATA_LEN, MESSAGE_HEADER_LEN, MESSAGE_START, Message, PARAM_HEADER_LEN, Param,
    decode_group, decode_messages, encode_group, encode_message,
};
pub use syn::{Session, SynParams, decode_syn, encode_syn};
pub use value::{decode_string, decode_uint, decode_uint16_list, encode_string, encode_uint};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_followed_by_its_checksum_sums_to_zero() {
        for data in [&b""[..], b"\x01", b"\xff\xff\x10", b"iAP2 checksum"] {
            let mut with_sum = data.to_vec();
            with_sum.push(checksum(data));
            let sum = with_sum.iter().fold(0u8, |s, &b| s.wrapping_add(b));
            assert_eq!(sum, 0);
        }
    }

    #[test]
    fn packet_round_trips() {
        for payload in [vec![], vec![0], vec![0xab; 300]] {
            let packet = Packet {
                control: Flags::from_names(["syn", "ack"]).unwrap(),
                seq: 0x9d,
                ack: 0x2b,
                session_id: 2,
                payload,
            };
            let bytes = encode_packet(&packet).unwrap();
            assert_eq!(decode_packet(&bytes).unwrap(), packet);
        }
    }

    #[test]
    fn largest_payload_encodes_and_one_more_fails() {
        let mut packet = Packet {
            payload: vec![1; MAX_PAYLOAD_LEN],
            ..Packet::default()
        };
        let bytes = encode_packet(&packet).unwrap();
        assert_eq!(bytes.len(), 65535);
        assert_eq!(decode_packet(&bytes).unwrap(), packet);
        packet.payload.push(1);
        assert_eq!(
            encode_packet(&packet),
            Err(Error::PayloadTooLong(MAX_PAYLOAD_LEN + 1))
        );
    }

    #[test]
    fn split_stream_handles_one_byte_at_a_time() {
        let packet = Packet {
            control: Flags::empty().with(Flag::Ack),
            seq: 1,
            ack: 2,
            session_id: 3,
            payload: b"hello".to_vec(),
        };
        let mut stream = DETECT.to_vec();
        stream.extend(encode_packet(&packet).unwrap());
        let mut rest = Vec::new();
        let mut frames = Vec::new();
        for &byte in &stream {
            rest.push(byte);
            let split = split_stream(&rest).unwrap();
            assert_eq!(split.skipped, 0);
            frames.extend(split.frames);
            rest = split.rest;
        }
        assert!(rest.is_empty());
        assert_eq!(frames, vec![Frame::Detect, Frame::Packet(packet)]);
    }

    #[test]
    fn syn_round_trips() {
        let params = SynParams {
            version: 1,
            max_outstanding: 127,
            max_packet_length: 65535,
            retransmit_timeout_ms: 2000,
            cumulative_ack_timeout_ms: 1000,
            max_retransmissions: 30,
            max_cumulative_acks: 6,
            sessions: vec![
                Session {
                    id: 1,
                    kind: Session::CONTROL,
                    version: 1,
                },
                Session {
                    id: 7,
                    kind: 200,
                    version: 3,
                },
            ],
        };
        assert_eq!(decode_syn(&encode_syn(&params)).unwrap(), params);
    }

    #[test]
    fn message_and_group_round_trip() {
        let group = vec![Param::new(0, encode_string("CarPlay")), Param::new(2, [6])];
        let message = Message {
            id: 0x4301,
            params: vec![
                Param::new(1, encode_group(&group).unwrap()),
                Param::new(2, encode_uint(7000, 4).unwrap()),
                Param::new(2, vec![]),
            ],
        };
        let bytes = encode_message(&message).unwrap();
        let decoded = decode_messages(&bytes).unwrap();
        assert_eq!(decoded, vec![message]);
        assert_eq!(decode_group(&decoded[0].params[0].data).unwrap(), group);
    }

    #[test]
    fn oversized_params_and_messages_fail() {
        let too_long = Param::new(0, vec![0; MAX_PARAM_DATA_LEN + 1]);
        assert!(matches!(
            encode_group(std::slice::from_ref(&too_long)),
            Err(Error::ParamTooLong(_))
        ));
        let fits = Param::new(0, vec![0; 65535 - MESSAGE_HEADER_LEN - PARAM_HEADER_LEN]);
        let message = Message {
            id: 1,
            params: vec![fits.clone()],
        };
        assert_eq!(encode_message(&message).unwrap().len(), 65535);
        let message = Message {
            id: 1,
            params: vec![fits, Param::new(1, vec![])],
        };
        assert!(matches!(
            encode_message(&message),
            Err(Error::MessageTooLong(_))
        ));
    }

    #[test]
    fn values_round_trip() {
        for text in ["", "en", "Café", "fe80::1234"] {
            assert_eq!(decode_string(&encode_string(text)).unwrap(), text);
        }
        for (value, size) in [(0, 1), (255, 1), (600, 2), (7000, 4), (u64::MAX, 8)] {
            assert_eq!(
                decode_uint(&encode_uint(value, size).unwrap()).unwrap(),
                value
            );
        }
    }
}
