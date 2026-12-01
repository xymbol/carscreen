//! Runs every case in `libs/iap2/tests.yaml`, as SPEC.md's "Testing" section
//! describes.

use std::path::Path;

use iap2::{Error, Flags, Frame, Message, Packet, Param, Session, SynParams, checked_int};
use serde_yaml::{Mapping, Value};

const EXPECTED_CASES: usize = 144;

fn tests_yaml() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/iap2/tests.yaml");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    serde_yaml::from_str(&text).expect("tests.yaml parses")
}

// Input helpers. A malformed test file panics; a value the library must
// reject comes back as an `Error`.

fn field<'a>(map: &'a Value, key: &str) -> &'a Value {
    map.get(key)
        .unwrap_or_else(|| panic!("missing key {key:?} in {map:?}"))
}

fn int(value: &Value) -> i128 {
    match value {
        Value::Number(n) => n
            .as_u64()
            .map(i128::from)
            .or_else(|| n.as_i64().map(i128::from))
            .unwrap_or_else(|| panic!("not an integer: {n}")),
        other => panic!("not an integer: {other:?}"),
    }
}

fn int_field<T: TryFrom<i128>>(map: &Value, key: &'static str) -> Result<T, Error> {
    checked_int(key, int(field(map, key)))
}

fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("not a string: {value:?}"))
}

fn bytes(value: &Value) -> Vec<u8> {
    hex::decode(text(value)).unwrap_or_else(|e| panic!("bad hex {value:?}: {e}"))
}

fn list(value: &Value) -> &[Value] {
    value
        .as_sequence()
        .unwrap_or_else(|| panic!("not a list: {value:?}"))
}

fn packet_in(map: &Value) -> Result<Packet, Error> {
    Ok(Packet {
        control: Flags::from_names(list(field(map, "control")).iter().map(text))?,
        seq: int_field(map, "seq")?,
        ack: int_field(map, "ack")?,
        session_id: int_field(map, "session_id")?,
        payload: bytes(field(map, "payload")),
    })
}

fn params_in(value: &Value) -> Result<Vec<Param>, Error> {
    list(value)
        .iter()
        .map(|p| Ok(Param::new(int_field(p, "id")?, bytes(field(p, "data")))))
        .collect()
}

fn syn_in(map: &Value) -> Result<SynParams, Error> {
    let sessions = list(field(map, "sessions"))
        .iter()
        .map(|s| {
            Ok(Session {
                id: int_field(s, "id")?,
                kind: int_field(s, "type")?,
                version: int_field(s, "version")?,
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(SynParams {
        version: int_field(map, "version")?,
        max_outstanding: int_field(map, "max_outstanding")?,
        max_packet_length: int_field(map, "max_packet_length")?,
        retransmit_timeout_ms: int_field(map, "retransmit_timeout_ms")?,
        cumulative_ack_timeout_ms: int_field(map, "cumulative_ack_timeout_ms")?,
        max_retransmissions: int_field(map, "max_retransmissions")?,
        max_cumulative_acks: int_field(map, "max_cumulative_acks")?,
        sessions,
    })
}

// Output helpers.

fn hex_out(data: &[u8]) -> Value {
    Value::from(hex::encode(data))
}

fn map_out<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Mapping(
        entries
            .into_iter()
            .map(|(k, v)| (Value::from(k), v))
            .collect::<Mapping>(),
    )
}

fn packet_fields(packet: &Packet) -> [(&'static str, Value); 5] {
    [
        (
            "control",
            Value::Sequence(
                packet
                    .control
                    .names()
                    .into_iter()
                    .map(Value::from)
                    .collect(),
            ),
        ),
        ("seq", Value::from(packet.seq)),
        ("ack", Value::from(packet.ack)),
        ("session_id", Value::from(packet.session_id)),
        ("payload", hex_out(&packet.payload)),
    ]
}

fn params_out(params: &[Param]) -> Value {
    Value::Sequence(
        params
            .iter()
            .map(|p| map_out([("id", Value::from(p.id)), ("data", hex_out(&p.data))]))
            .collect(),
    )
}

fn frame_out(frame: &Frame) -> Value {
    match frame {
        Frame::Detect => map_out([("type", Value::from("detect"))]),
        Frame::Packet(packet) => {
            let mut map = Mapping::new();
            map.insert("type".into(), "packet".into());
            for (k, v) in packet_fields(packet) {
                map.insert(k.into(), v);
            }
            Value::Mapping(map)
        }
    }
}

fn syn_out(syn: &SynParams) -> Value {
    let sessions = syn
        .sessions
        .iter()
        .map(|s| {
            map_out([
                ("id", Value::from(s.id)),
                ("type", Value::from(s.kind)),
                ("version", Value::from(s.version)),
            ])
        })
        .collect();
    map_out([
        ("version", Value::from(syn.version)),
        ("max_outstanding", Value::from(syn.max_outstanding)),
        ("max_packet_length", Value::from(syn.max_packet_length)),
        (
            "retransmit_timeout_ms",
            Value::from(syn.retransmit_timeout_ms),
        ),
        (
            "cumulative_ack_timeout_ms",
            Value::from(syn.cumulative_ack_timeout_ms),
        ),
        ("max_retransmissions", Value::from(syn.max_retransmissions)),
        ("max_cumulative_acks", Value::from(syn.max_cumulative_acks)),
        ("sessions", Value::Sequence(sessions)),
    ])
}

fn messages_out(messages: &[Message]) -> Value {
    Value::Sequence(
        messages
            .iter()
            .map(|m| map_out([("id", Value::from(m.id)), ("params", params_out(&m.params))]))
            .collect(),
    )
}

fn run(function: &str, input: &Value) -> Result<Value, Error> {
    Ok(match function {
        "checksum" => Value::from(iap2::checksum(&bytes(input))),
        "encode_packet" => hex_out(&iap2::encode_packet(&packet_in(input)?)?),
        "decode_packet" => map_out(packet_fields(&iap2::decode_packet(&bytes(input))?)),
        "split_stream" => {
            let split = iap2::split_stream(&bytes(input))?;
            map_out([
                (
                    "frames",
                    Value::Sequence(split.frames.iter().map(frame_out).collect()),
                ),
                ("skipped", Value::from(split.skipped as u64)),
                ("rest", hex_out(&split.rest)),
            ])
        }
        "encode_syn" => hex_out(&iap2::encode_syn(&syn_in(input)?)),
        "decode_syn" => syn_out(&iap2::decode_syn(&bytes(input))?),
        "encode_message" => {
            let message = Message {
                id: int_field(input, "id")?,
                params: params_in(field(input, "params"))?,
            };
            hex_out(&iap2::encode_message(&message)?)
        }
        "decode_messages" => messages_out(&iap2::decode_messages(&bytes(input))?),
        "encode_group" => hex_out(&iap2::encode_group(&params_in(input)?)?),
        "decode_group" => params_out(&iap2::decode_group(&bytes(input))?),
        "encode_string" => hex_out(&iap2::encode_string(text(input))),
        "decode_string" => Value::from(iap2::decode_string(&bytes(input))?),
        "encode_uint" => {
            let value: u64 = int_field(input, "value")?;
            let size: usize = int_field(input, "size")?;
            hex_out(&iap2::encode_uint(value, size)?)
        }
        "decode_uint" => Value::from(iap2::decode_uint(&bytes(input))?),
        "decode_uint16_list" => Value::Sequence(
            iap2::decode_uint16_list(&bytes(input))?
                .into_iter()
                .map(Value::from)
                .collect(),
        ),
        other => panic!("tests.yaml names an unknown function {other:?}"),
    })
}

/// YAML integers parse as unsigned when non-negative; normalize so that
/// numbers compare by value whatever their internal representation.
fn normalize(value: &Value) -> Value {
    match value {
        Value::Number(n) => match n.as_u64() {
            Some(u) => Value::from(u),
            None => value.clone(),
        },
        Value::Sequence(items) => Value::Sequence(items.iter().map(normalize).collect()),
        Value::Mapping(map) => Value::Mapping(
            map.iter()
                .map(|(k, v)| (normalize(k), normalize(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[test]
fn every_tests_yaml_case_passes() {
    let doc = tests_yaml();
    let mut total = 0;
    let mut failures = Vec::new();

    for (key, cases) in doc.as_mapping().expect("top level is a map") {
        let function = text(key);
        if function == "version" {
            continue;
        }
        for case in list(cases) {
            total += 1;
            let name = text(field(case, "name"));
            let input = field(case, "input");
            let result = run(function, input);
            let wants_error = case.get("error").and_then(Value::as_bool) == Some(true);
            match (wants_error, result) {
                (true, Err(_)) => {}
                (true, Ok(got)) => failures.push(format!(
                    "{function} / {name}: expected an error, got {got:?}"
                )),
                (false, Err(e)) => failures.push(format!("{function} / {name}: error {e}")),
                (false, Ok(got)) => {
                    let want = normalize(field(case, "output"));
                    if normalize(&got) != want {
                        failures.push(format!(
                            "{function} / {name}:\n  want {want:?}\n  got  {got:?}"
                        ));
                    }
                }
            }
        }
    }

    println!("{} of {total} cases pass", total - failures.len());
    assert!(
        failures.is_empty(),
        "failing cases:\n{}",
        failures.join("\n")
    );
    assert_eq!(total, EXPECTED_CASES, "tests.yaml case count changed");
}
