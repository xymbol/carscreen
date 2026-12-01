//! Runs every case in `libs/airplay/tests.yaml`, as SPEC.md's "Testing"
//! section describes.

use std::path::Path;

use airplay::{
    Channel, DEFAULT_MAX_CHUNK, HidField, RtpHeader, ScreenHeader, ScreenRead, Side, Tlv8Item,
    Touch,
};
use serde_yaml::{Mapping, Value};

const EXPECTED_CASES: usize = 160;

fn tests_yaml() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/airplay/tests.yaml");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    serde_yaml::from_str(&tag_big_integers(&text)).expect("tests.yaml parses")
}

const BIG_INTEGER_TAG: &str = "bigint";

/// serde_yaml rejects plain integers beyond 64 bits, so the file would not
/// load at all. Rewrite such a scalar as a tagged string for `int` to read.
fn tag_big_integers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let (head, token) = line.rsplit_once(' ').unwrap_or(("", line));
        let digits = token.strip_prefix('-').unwrap_or(token);
        let is_integer = !digits.is_empty()
            && !digits.starts_with('0')
            && digits.bytes().all(|b| b.is_ascii_digit());
        if is_integer && token.parse::<i64>().is_err() && token.parse::<u64>().is_err() {
            out.push_str(&format!("{head} !{BIG_INTEGER_TAG} '{token}'"));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// Why a case failed: the library rejected it, or the harness could not turn
/// an input value into the library's types (an integer out of range, a
/// required key missing).
enum Fail {
    Library(airplay::Error),
    Input(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Library(e) => write!(f, "{e}"),
            Fail::Input(message) => f.write_str(message),
        }
    }
}

impl From<airplay::Error> for Fail {
    fn from(e: airplay::Error) -> Self {
        Fail::Library(e)
    }
}

type Outcome<T> = Result<T, Fail>;

// Input helpers. A malformed test file panics; a value the spec says to
// reject comes back as a `Fail`.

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
        Value::Tagged(tagged) if tagged.tag == BIG_INTEGER_TAG => text(&tagged.value)
            .parse()
            .unwrap_or_else(|e| panic!("bad big integer {tagged:?}: {e}")),
        other => panic!("not an integer: {other:?}"),
    }
}

fn checked<T: TryFrom<i128>>(key: &str, value: &Value) -> Outcome<T> {
    let n = int(value);
    T::try_from(n).map_err(|_| Fail::Input(format!("{key} = {n} is out of range")))
}

fn int_field<T: TryFrom<i128>>(map: &Value, key: &str) -> Outcome<T> {
    checked(key, field(map, key))
}

fn optional<T: TryFrom<i128>>(map: &Value, key: &str) -> Outcome<Option<T>> {
    map.get(key).map(|v| checked(key, v)).transpose()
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

fn hex_list(value: &Value) -> Vec<Vec<u8>> {
    list(value).iter().map(bytes).collect()
}

fn header_in(map: &Value) -> Outcome<ScreenHeader> {
    let opcode: u8 = optional(map, "opcode")?.ok_or(Fail::Input("opcode is required".into()))?;
    let params = map.get("params").map(hex_list).unwrap_or_default();
    Ok(ScreenHeader {
        body_size: optional(map, "body_size")?.unwrap_or(0),
        marker: optional(map, "marker")?.unwrap_or(0),
        flags: optional(map, "flags")?.unwrap_or(0),
        ..ScreenHeader::new(opcode.into())
    }
    .with_params(&params)?)
}

fn hid_field_in(map: &Value) -> Outcome<HidField> {
    let collection: i64 = int_field(map, "collection")?;
    Ok(HidField {
        report_id: int_field(map, "report_id")?,
        usage_page: int_field(map, "usage_page")?,
        usage: int_field(map, "usage")?,
        bit_offset: int_field(map, "bit_offset")?,
        bit_size: int_field(map, "bit_size")?,
        logical_min: int_field(map, "logical_min")?,
        logical_max: int_field(map, "logical_max")?,
        relative: field(map, "relative")
            .as_bool()
            .expect("relative is a bool"),
        collection: usize::try_from(collection).ok(),
    })
}

// Output helpers.

fn hex_out(data: &[u8]) -> Value {
    Value::from(hex::encode(data))
}

fn hex_list_out<B: AsRef<[u8]>>(items: &[B]) -> Value {
    Value::Sequence(items.iter().map(|b| hex_out(b.as_ref())).collect())
}

fn map_out<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Mapping(
        entries
            .into_iter()
            .map(|(k, v)| (Value::from(k), v))
            .collect::<Mapping>(),
    )
}

fn header_out(header: &ScreenHeader) -> Value {
    map_out([
        ("body_size", Value::from(header.body_size)),
        ("opcode", Value::from(u8::from(header.opcode))),
        ("marker", Value::from(header.marker)),
        ("flags", Value::from(header.flags)),
        ("params", hex_list_out(&header.params)),
    ])
}

fn hid_field_out(f: &HidField) -> Value {
    map_out([
        ("report_id", Value::from(f.report_id)),
        ("usage_page", Value::from(f.usage_page)),
        ("usage", Value::from(f.usage)),
        ("bit_offset", Value::from(f.bit_offset)),
        ("bit_size", Value::from(f.bit_size)),
        ("logical_min", Value::from(f.logical_min)),
        ("logical_max", Value::from(f.logical_max)),
        ("relative", Value::from(f.relative)),
        (
            "collection",
            Value::from(f.collection.map_or(-1, |c| c as i64)),
        ),
    ])
}

fn touch_out(t: &Touch) -> Value {
    map_out([
        ("tip", Value::from(t.tip)),
        ("x", Value::from(t.x)),
        ("y", Value::from(t.y)),
        ("x_min", Value::from(t.x_min)),
        ("x_max", Value::from(t.x_max)),
        ("y_min", Value::from(t.y_min)),
        ("y_max", Value::from(t.y_max)),
    ])
}

fn sealed_out(sealed: &airplay::Sealed) -> Value {
    map_out([
        ("data", hex_out(&sealed.data)),
        ("counter", Value::from(sealed.counter)),
    ])
}

fn run(function: &str, input: &Value) -> Outcome<Value> {
    Ok(match function {
        "tlv8_encode" => {
            let items = list(input)
                .iter()
                .map(|item| {
                    Ok(Tlv8Item::new(
                        int_field(item, "type")?,
                        bytes(field(item, "value")),
                    ))
                })
                .collect::<Outcome<Vec<_>>>()?;
            hex_out(&airplay::tlv8_encode(&items))
        }
        "tlv8_decode" => Value::Sequence(
            airplay::tlv8_decode(&bytes(input))?
                .iter()
                .map(|item| {
                    map_out([
                        ("type", Value::from(item.kind)),
                        ("value", hex_out(&item.value)),
                    ])
                })
                .collect(),
        ),
        "hkdf_sha512" => hex_out(&airplay::hkdf_sha512(
            text(field(input, "salt")),
            &bytes(field(input, "ikm")),
            text(field(input, "info")),
            optional(input, "length")?.unwrap_or(32),
        )?),
        "channel_keys" => {
            let channel = Channel::parse(
                text(field(input, "channel")),
                optional(input, "stream_connection_id")?,
            )?;
            let side: Side = text(field(input, "side")).parse()?;
            let keys = airplay::channel_keys(&bytes(field(input, "shared_secret")), channel, side)?;
            map_out([
                ("read_key", hex_out(&keys.read_key)),
                ("write_key", hex_out(&keys.write_key)),
            ])
        }
        "nonce" => hex_out(&airplay::nonce(checked("counter", input)?)),
        "seal_frames" => sealed_out(&airplay::seal_frames(
            &bytes(field(input, "key")),
            int_field(input, "counter")?,
            &bytes(field(input, "plaintext")),
            optional(input, "max_chunk")?.unwrap_or(DEFAULT_MAX_CHUNK),
        )?),
        "open_frames" => {
            let data = bytes(field(input, "data"));
            let opened = airplay::open_frames(
                &bytes(field(input, "key")),
                int_field(input, "counter")?,
                &data,
            )?;
            map_out([
                ("plaintext", hex_out(&opened.plaintext)),
                ("counter", Value::from(opened.counter)),
                ("rest", hex_out(opened.rest)),
            ])
        }
        "encode_screen_header" => hex_out(&airplay::encode_screen_header(&header_in(input)?)),
        "decode_screen_header" => header_out(&airplay::decode_screen_header(&bytes(input))?),
        "encode_f32_pair" => {
            let number = |key| field(input, key).as_f64().expect("a number") as f32;
            hex_out(&airplay::encode_f32_pair(number("a"), number("b")))
        }
        "decode_f32_pair" => {
            let (a, b) = airplay::decode_f32_pair(&bytes(input))?;
            map_out([
                ("a", Value::from(f64::from(a))),
                ("b", Value::from(f64::from(b))),
            ])
        }
        "seal_screen_frame" => sealed_out(&airplay::seal_screen_frame(
            &bytes(field(input, "key")),
            int_field(input, "counter")?,
            &header_in(field(input, "header"))?,
            &bytes(field(input, "payload")),
        )?),
        "open_screen_frame" => {
            let data = bytes(field(input, "data"));
            let counter: u64 = int_field(input, "counter")?;
            match airplay::open_screen_frame(&bytes(field(input, "key")), counter, &data)? {
                ScreenRead::Incomplete => map_out([
                    ("complete", Value::from(false)),
                    ("counter", Value::from(counter)),
                    ("rest", hex_out(&data)),
                ]),
                ScreenRead::Complete(frame) => map_out([
                    ("complete", Value::from(true)),
                    ("header", header_out(&frame.header)),
                    ("payload", hex_out(&frame.payload)),
                    ("counter", Value::from(frame.counter)),
                    ("rest", hex_out(frame.rest)),
                ]),
            }
        }
        "split_annexb" => hex_list_out(&airplay::split_annexb(&bytes(input))?),
        "join_avcc" => hex_out(&airplay::join_avcc(&hex_list(input))?),
        "split_avcc" => hex_list_out(&airplay::split_avcc(&bytes(input))?),
        "avc_config" => hex_out(&airplay::avc_config(
            &hex_list(field(input, "sps")),
            &hex_list(field(input, "pps")),
        )?),
        "parse_avc_config" => {
            let config = airplay::parse_avc_config(&bytes(input))?;
            map_out([
                ("profile", Value::from(config.profile)),
                ("compatibility", Value::from(config.compatibility)),
                ("level", Value::from(config.level)),
                ("length_size", Value::from(config.length_size)),
                ("sps", hex_list_out(&config.sps)),
                ("pps", hex_list_out(&config.pps)),
            ])
        }
        "hid_input_fields" => Value::Sequence(
            airplay::hid_input_fields(&bytes(input))?
                .iter()
                .map(hid_field_out)
                .collect(),
        ),
        "hid_read" => {
            let report = bytes(field(input, "report"));
            let value = airplay::hid_read(&report, &hid_field_in(field(input, "field"))?)?;
            value.map_or(Value::Null, Value::from)
        }
        "hid_touches" => Value::Sequence(
            airplay::hid_touches(
                &bytes(field(input, "descriptor")),
                &bytes(field(input, "report")),
            )?
            .iter()
            .map(touch_out)
            .collect(),
        ),
        "seal_audio_packet" => {
            let h = field(input, "header");
            let header = RtpHeader {
                payload_type: int_field(h, "payload_type")?,
                marker: h.get("marker").and_then(Value::as_bool).unwrap_or(false),
                seq: int_field(h, "seq")?,
                timestamp: int_field(h, "timestamp")?,
                ssrc: optional(h, "ssrc")?.unwrap_or(0),
            };
            let sealed = airplay::seal_audio_packet(
                &bytes(field(input, "key")),
                int_field(input, "counter")?,
                &header,
                &bytes(field(input, "payload")),
            )?;
            map_out([
                ("data", hex_out(&sealed.data)),
                ("counter", Value::from(sealed.counter)),
            ])
        }
        "open_audio_packet" => {
            let opened = airplay::open_audio_packet(
                &bytes(field(input, "key")),
                &bytes(field(input, "data")),
            )?;
            let h = opened.header;
            map_out([
                (
                    "header",
                    map_out([
                        ("payload_type", Value::from(h.payload_type)),
                        ("marker", Value::from(h.marker)),
                        ("seq", Value::from(h.seq)),
                        ("timestamp", Value::from(h.timestamp)),
                        ("ssrc", Value::from(h.ssrc)),
                    ]),
                ),
                ("payload", hex_out(&opened.payload)),
                ("counter", Value::from(opened.counter)),
            ])
        }
        "audio_format" => {
            let format = airplay::audio_format(checked("value", input)?)?;
            map_out([
                ("codec", Value::from(format.codec.name())),
                ("sample_rate", Value::from(format.sample_rate)),
                ("bits", format.bits.map_or(Value::Null, Value::from)),
                ("channels", Value::from(format.channels)),
            ])
        }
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
                (true, Err(e)) => println!("{function} / {name}: fails as expected: {e}"),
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
