//! Runs every case in `libs/session/tests.yaml`, as its SPEC.md "Testing"
//! section describes.

use std::path::Path;

use carplay_sender::audio::{AudioSetup, choose_audio_format};
use carplay_sender::modes::{ACCESSORY, CONTROLLER, MAIN_AUDIO, MAIN_SCREEN, Modes, Resource};
use carplay_sender::{media_times, ntp_from_nanos, srp_client, timing_response};
use serde_yaml::{Mapping, Value};

const EXPECTED_CASES: usize = 69;

fn tests_yaml() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/session/tests.yaml");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    serde_yaml::from_str(&text).expect("tests.yaml parses")
}

fn field<'a>(map: &'a Value, key: &str) -> &'a Value {
    map.get(key)
        .unwrap_or_else(|| panic!("missing key {key:?} in {map:?}"))
}

fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("not a string: {value:?}"))
}

fn bytes(value: &Value) -> Vec<u8> {
    hex::decode(text(value)).unwrap_or_else(|e| panic!("bad hex {value:?}: {e}"))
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

fn hex_out(data: &[u8]) -> Value {
    Value::from(hex::encode(data))
}

fn run(function: &str, input: &Value) -> anyhow::Result<Value> {
    match function {
        "srp_client" => {
            let username = input.get("username").map_or("Pair-Setup", text);
            let out = srp_client(
                &bytes(field(input, "salt")),
                &bytes(field(input, "a")),
                &bytes(field(input, "b_pub")),
                username,
                text(field(input, "password")),
            )?;
            let mut map = Mapping::new();
            map.insert("a_pub".into(), hex_out(&out.a_pub));
            map.insert("session_key".into(), hex_out(&out.session_key));
            map.insert("client_proof".into(), hex_out(&out.client_proof));
            map.insert("server_proof".into(), hex_out(&out.server_proof));
            Ok(Value::Mapping(map))
        }
        "timing_response" => {
            let now = u64::try_from(int(field(input, "now")))?;
            Ok(hex_out(&timing_response(
                &bytes(field(input, "request")),
                now,
            )?))
        }
        "ntp_from_nanos" => Ok(Value::from(ntp_from_nanos(int(input))?)),
        "media_times" => {
            let times = media_times(int(input))?;
            let mut map = Mapping::new();
            map.insert("frame".into(), Value::from(times.frame));
            map.insert("timing".into(), Value::from(times.timing));
            Ok(Value::Mapping(map))
        }
        "choose_audio_format" => {
            let formats = match to_plist(field(input, "audio_formats")) {
                plist::Value::Array(items) => items,
                other => panic!("audio_formats is not a list: {other:?}"),
            };
            let supported: Vec<u64> = field(input, "supported")
                .as_sequence()
                .expect("a list")
                .iter()
                .map(|v| u64::try_from(int(v)).expect("a mask"))
                .collect();
            let chosen = choose_audio_format(
                &formats,
                text(field(input, "audio_type")),
                i64::try_from(int(field(input, "stream_type")))?,
                &supported,
            );
            Ok(chosen.map_or(Value::Null, Value::from))
        }
        "audio_setup" => {
            let mut setup = AudioSetup::media(
                i64::try_from(int(field(input, "stream_connection_id")))?,
                u64::try_from(int(field(input, "audio_format")))?,
                u16::try_from(int(field(input, "control_port")))?,
            );
            if let Some(v) = input.get("latency_ms") {
                setup.latency_ms = i64::try_from(int(v))?;
            }
            if let Some(v) = input.get("stream_type") {
                setup.stream_type = i64::try_from(int(v))?;
            }
            if let Some(v) = input.get("audio_type") {
                setup.audio_type = text(v).to_owned();
            }
            Ok(from_plist(&setup.request()?))
        }
        "modes_from_info" => Ok(state_out(&Modes::from_info(Some(&to_dict(input))))),
        "modes_apply" => {
            let state = state_in(field(input, "state"));
            let actor = match text(field(input, "from")) {
                "accessory" => ACCESSORY,
                "controller" => CONTROLLER,
                other => panic!("unknown side {other:?}"),
            };
            let applied = state.apply(actor, &to_dict(field(input, "request")));
            let mut map = Mapping::new();
            map.insert("accepted".into(), Value::from(applied.is_some()));
            map.insert(
                "state".into(),
                state_out(applied.as_ref().unwrap_or(&state)),
            );
            Ok(Value::Mapping(map))
        }
        "modes_changed" => Ok(from_plist(&state_in(input).view())),
        "modes_scenario" => {
            let mut modes = Modes::from_info(Some(&to_dict(field(input, "info_modes"))));
            let mut entries = Vec::new();
            for step in field(input, "steps").as_sequence().expect("steps") {
                let (reply, send) = match text(field(step, "event")) {
                    "changeModes" => (
                        from_plist(&modes.change_modes(&to_dict(field(step, "request")))),
                        Value::Null,
                    ),
                    "start" | "requestUI" => (
                        Value::Null,
                        modes
                            .phone_take(MAIN_SCREEN)
                            .map_or(Value::Null, |v| from_plist(&v)),
                    ),
                    "audio" => (
                        Value::Null,
                        modes
                            .phone_take(MAIN_AUDIO)
                            .map_or(Value::Null, |v| from_plist(&v)),
                    ),
                    other => panic!("unknown event {other:?}"),
                };
                let mut map = Mapping::new();
                map.insert("reply".into(), reply);
                map.insert("send".into(), send);
                entries.push(Value::Mapping(map));
            }
            Ok(Value::Sequence(entries))
        }
        other => panic!("unknown function {other:?} in tests.yaml"),
    }
}

fn to_plist(value: &Value) -> plist::Value {
    match value {
        Value::Null => plist::Value::String(String::new()),
        Value::Bool(b) => plist::Value::Boolean(*b),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => plist::Value::Integer(i.into()),
            (None, Some(u)) => plist::Value::Integer(u.into()),
            _ => plist::Value::Real(n.as_f64().expect("a number")),
        },
        Value::String(s) => plist::Value::String(s.clone()),
        Value::Sequence(items) => plist::Value::Array(items.iter().map(to_plist).collect()),
        Value::Mapping(map) => plist::Value::Dictionary(
            map.iter()
                .map(|(k, v)| (text(k).to_owned(), to_plist(v)))
                .collect(),
        ),
        Value::Tagged(t) => to_plist(&t.value),
    }
}

fn to_dict(value: &Value) -> plist::Dictionary {
    to_plist(value).into_dictionary().expect("a map")
}

fn from_plist(value: &plist::Value) -> Value {
    match value {
        plist::Value::Boolean(b) => Value::from(*b),
        plist::Value::Integer(i) => match i.as_signed() {
            Some(n) if n >= 0 => Value::from(n as u64),
            Some(n) => Value::from(n),
            None => Value::from(i.as_unsigned().expect("an integer")),
        },
        plist::Value::String(s) => Value::from(s.as_str()),
        plist::Value::Array(items) => Value::Sequence(items.iter().map(from_plist).collect()),
        plist::Value::Dictionary(d) => Value::Mapping(
            d.iter()
                .map(|(k, v)| (Value::from(k.as_str()), from_plist(v)))
                .collect(),
        ),
        other => panic!("unexpected plist value {other:?}"),
    }
}

fn get_i64(map: &Value, key: &str) -> i64 {
    i64::try_from(int(field(map, key))).expect("fits i64")
}

fn resource_in(map: &Value) -> Resource {
    Resource {
        user: get_i64(map, "user"),
        owner: get_i64(map, "owner"),
        take_constraint: get_i64(map, "take_constraint"),
        borrow_constraint: get_i64(map, "borrow_constraint"),
        unborrow_constraint: get_i64(map, "unborrow_constraint"),
        borrows: get_i64(map, "borrows"),
    }
}

fn state_in(map: &Value) -> Modes {
    let speech = field(map, "speech");
    Modes {
        screen: resource_in(field(map, "screen")),
        audio: resource_in(field(map, "audio")),
        phone_call: get_i64(map, "phone_call"),
        turn_by_turn: get_i64(map, "turn_by_turn"),
        speech_entity: get_i64(speech, "entity"),
        speech_mode: get_i64(speech, "mode"),
    }
}

fn number(n: i64) -> Value {
    if n >= 0 {
        Value::from(n as u64)
    } else {
        Value::from(n)
    }
}

fn resource_out(r: &Resource) -> Value {
    let mut map = Mapping::new();
    map.insert("user".into(), number(r.user));
    map.insert("owner".into(), number(r.owner));
    map.insert("take_constraint".into(), number(r.take_constraint));
    map.insert("borrow_constraint".into(), number(r.borrow_constraint));
    map.insert("unborrow_constraint".into(), number(r.unborrow_constraint));
    map.insert("borrows".into(), number(r.borrows));
    Value::Mapping(map)
}

fn state_out(m: &Modes) -> Value {
    let mut speech = Mapping::new();
    speech.insert("entity".into(), number(m.speech_entity));
    speech.insert("mode".into(), number(m.speech_mode));
    let mut map = Mapping::new();
    map.insert("screen".into(), resource_out(&m.screen));
    map.insert("audio".into(), resource_out(&m.audio));
    map.insert("phone_call".into(), number(m.phone_call));
    map.insert("turn_by_turn".into(), number(m.turn_by_turn));
    map.insert("speech".into(), Value::Mapping(speech));
    Value::Mapping(map)
}

/// Numbers compare by value; maps compare without regard to key order.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x.as_i64() == y.as_i64() && x.as_u64() == y.as_u64() && x.as_f64() == y.as_f64()
        }
        (Value::Sequence(x), Value::Sequence(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Value::Mapping(x), Value::Mapping(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

#[test]
fn every_tests_yaml_case_passes() {
    let doc = tests_yaml();
    let mut cases = 0;
    let mut failures = Vec::new();
    for (function, list) in doc.as_mapping().expect("top-level map") {
        let function = text(function);
        if function == "version" {
            continue;
        }
        for case in list.as_sequence().expect("list of cases") {
            cases += 1;
            let name = text(field(case, "name"));
            let result = run(function, field(case, "input"));
            let expects_error = case.get("error").and_then(Value::as_bool) == Some(true);
            match (result, expects_error) {
                (Ok(_), true) => failures.push(format!("{function} / {name}: expected an error")),
                (Err(e), false) => failures.push(format!("{function} / {name}: failed: {e:#}")),
                (Ok(got), false) => {
                    let want = field(case, "output");
                    if !same(&got, want) {
                        failures.push(format!(
                            "{function} / {name}:\n  want {want:?}\n  got  {got:?}"
                        ));
                    }
                }
                (Err(_), true) => {}
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(cases, EXPECTED_CASES, "case count changed");
}
