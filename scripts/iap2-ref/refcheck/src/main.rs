use bytes::BytesMut;
use deku::prelude::*;
use iap2_proto::iap2::Iap2Codec;
use iap2_proto::ops::control::*;
use iap2_proto::packet::*;
use iap2_proto::stream::*;
use serde_yaml::{Mapping, Value};
use tokio_util::codec::Decoder;

type R = Result<Value, String>;
fn hx(v: &Value) -> Vec<u8> { hex::decode(v.as_str().unwrap()).unwrap() }
fn hs(b: &[u8]) -> Value { Value::String(hex::encode(b)) }
fn int(v: &Value) -> i128 { v.as_i64().map(|x| x as i128).or(v.as_u64().map(|x| x as i128)).unwrap() }
fn u8f(v: &Value) -> Result<u8, String> { u8::try_from(int(v)).map_err(|_| "range".into()) }
fn u16f(v: &Value) -> Result<u16, String> { u16::try_from(int(v)).map_err(|_| "range".into()) }
fn map(pairs: Vec<(&str, Value)>) -> Value { let mut m = Mapping::new(); for (k, v) in pairs { m.insert(Value::String(k.into()), v); } Value::Mapping(m) }
const FLAGS: [&str; 5] = ["syn", "ack", "eak", "rst", "sleep"];
fn flags_out(c: &ControlByte) -> Value {
    let set = [c.syn, c.ack, c.eak, c.rst, c.sleep];
    Value::Sequence(FLAGS.iter().zip(set).filter(|(_, s)| *s).map(|(n, _)| Value::String(n.to_string())).collect())
}
fn flags_in(v: &Value) -> Result<ControlByte, String> {
    let mut c = ControlByte::default();
    for f in v.as_sequence().unwrap() {
        match f.as_str().unwrap() { "syn" => c.syn = true, "ack" => c.ack = true, "eak" => c.eak = true, "rst" => c.rst = true, "sleep" => c.sleep = true, _ => return Err("flag".into()) }
    }
    Ok(c)
}
fn pkt_out(p: &Packet) -> Vec<(&'static str, Value)> {
    vec![("control", flags_out(&p.header.control)), ("seq", p.header.seq.into()), ("ack", p.header.ack.into()), ("session_id", p.header.session_id.into()), ("payload", hs(&p.payload))]
}
fn param_out(p: &Parameter) -> Value { map(vec![("id", p.id.0.into()), ("data", hs(&p.data))]) }
fn params_in(v: &Value) -> Result<Vec<Parameter>, String> {
    v.as_sequence().unwrap().iter().map(|p| Ok(Parameter::new(ParameterId(u16f(&p["id"])?), hx(&p["data"])))).collect()
}

fn run(f: &str, i: &Value) -> R {
    match f {
        "checksum" => Ok((hx(i).calculate_checksum() as u64).into()),
        "encode_packet" => {
            let p = Packet::new(flags_in(&i["control"])?, u8f(&i["seq"])?, u8f(&i["ack"])?, u8f(&i["session_id"])?, hx(&i["payload"]));
            Ok(hs(&p.to_bytes().map_err(|e| e.to_string())?))
        }
        "decode_packet" => {
            let b = hx(i);
            match Frame::read(&b) {
                Ok((Frame::Iap2(p), n)) if n == b.len() => Ok(map(pkt_out(&p))),
                Ok(_) => Err("not one packet".into()),
                Err(e) => Err(e.to_string()),
            }
        }
        "split_stream" => {
            let b = hx(i);
            let mut buf = BytesMut::from(&b[..]);
            let mut frames = vec![];
            let mut c = Iap2Codec;
            let mut consumed_frames = 0usize;
            loop {
                match c.decode(&mut buf) {
                    Ok(Some(Frame::Detect(_))) => { frames.push(map(vec![("type", "detect".into())])); consumed_frames += 6; }
                    Ok(Some(Frame::Iap2(p))) => { consumed_frames += p.header.length as usize; let mut v = vec![("type", Value::from("packet"))]; v.extend(pkt_out(&p)); frames.push(map(v)); }
                    Ok(None) => break,
                    Err(e) => return Err(e.to_string()),
                }
            }
            let skipped = (b.len() - buf.len()).checked_sub(consumed_frames).ok_or("reference consumed fewer bytes than its length field")?;
            Ok(map(vec![("frames", Value::Sequence(frames)), ("skipped", (skipped as u64).into()), ("rest", hs(&buf))]))
        }
        "encode_syn" => {
            let mut s = SynPayload::new();
            s.version = u8f(&i["version"])?; s.max_outstanding = u8f(&i["max_outstanding"])?; s.max_length = u16f(&i["max_packet_length"])?;
            s.retx_timeout = u16f(&i["retransmit_timeout_ms"])?; s.cumack_timeout = u16f(&i["cumulative_ack_timeout_ms"])?;
            s.max_retx = u8f(&i["max_retransmissions"])?; s.max_cumack = u8f(&i["max_cumulative_acks"])?;
            for e in i["sessions"].as_sequence().unwrap() {
                let t = SessionType::try_from(u8f(&e["type"])?).map_err(|_| "type")?;
                s.sessions.push(SessionEntry { id: u8f(&e["id"])?, session_type: t, version: u8f(&e["version"])? });
            }
            Ok(hs(&s.to_bytes()))
        }
        "decode_syn" => {
            let s = SynPayload::from_bytes(&hx(i))?;
            let sess = s.sessions.iter().map(|e| map(vec![("id", e.id.into()), ("type", (e.session_type as u8).into()), ("version", e.version.into())])).collect();
            Ok(map(vec![("version", s.version.into()), ("max_outstanding", s.max_outstanding.into()), ("max_packet_length", s.max_length.into()),
                ("retransmit_timeout_ms", s.retx_timeout.into()), ("cumulative_ack_timeout_ms", s.cumack_timeout.into()),
                ("max_retransmissions", s.max_retx.into()), ("max_cumulative_acks", s.max_cumack.into()), ("sessions", Value::Sequence(sess))]))
        }
        "encode_message" => {
            let id = u16f(&i["id"])?;
            let mut hb = vec![0x40, 0x40, 0x00, 0x06]; hb.extend_from_slice(&id.to_be_bytes());
            let (_, hm) = ControlMessage::from_bytes((&hb, 0)).map_err(|e| e.to_string())?; let mid = hm.message_id;
            let m = ControlMessage::new(mid, params_in(&i["params"])?);
            Ok(hs(&m.to_bytes().map_err(|e| e.to_string())?))
        }
        "decode_messages" => {
            let b = hx(i);
            let (_, set) = ControlMessageSet::from_bytes((&b, 0)).map_err(|e| e.to_string())?;
            if set.messages.is_empty() { return Err("empty".into()); }
            Ok(Value::Sequence(set.messages.iter().map(|m| {
                let id: u16 = match m.message_id { ControlMessageId::Unknown(x) => x, other => other.deku_id().unwrap() };
                map(vec![("id", id.into()), ("params", Value::Sequence(m.parameters.iter().map(param_out).collect()))])
            }).collect()))
        }
        "encode_group" => {
            let ps = params_in(i)?;
            let p = Parameter::new(ParameterId(0), ps);
            Ok(hs(&p.data))
        }
        "decode_group" => <Vec<Parameter>>::try_from_param(&hx(i)).map(|v| Value::Sequence(v.iter().map(param_out).collect())).ok_or("none".into()),
        "encode_string" => Ok(hs(&Parameter::new(ParameterId(0), i.as_str().unwrap()).data)),
        "decode_string" => String::try_from_param(&hx(i)).map(Value::String).ok_or("none".into()),
        "encode_uint" => {
            let v = int(&i["value"]);
            let d = match int(&i["size"]) {
                1 => Parameter::new(ParameterId(0), u8::try_from(v).map_err(|_| "r")?).data,
                2 => Parameter::new(ParameterId(0), u16::try_from(v).map_err(|_| "r")?).data,
                4 => Parameter::new(ParameterId(0), u32::try_from(v).map_err(|_| "r")?).data,
                8 => Parameter::new(ParameterId(0), u64::try_from(v).map_err(|_| "r")?).data,
                _ => return Err("size".into()),
            };
            Ok(hs(&d))
        }
        "decode_uint" => {
            let b = hx(i);
            match b.len() {
                1 => u8::try_from_param(&b).map(|x| (x as u64).into()),
                2 => u16::try_from_param(&b).map(|x| (x as u64).into()),
                4 => u32::try_from_param(&b).map(|x| (x as u64).into()),
                8 => Some(u64::from_be_bytes(b[..].try_into().unwrap()).into()), // reference has no u64 reader
                _ => None,
            }.ok_or("len".into())
        }
        "decode_uint16_list" => <Vec<u16>>::try_from_param(&hx(i)).map(|v| Value::Sequence(v.into_iter().map(Value::from).collect())).ok_or("none".into()),
        _ => Err(format!("no adapter for {f}")),
    }
}

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc: Value = serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (mut pass, mut fail) = (0, 0);
    for (k, cases) in doc.as_mapping().unwrap() {
        let f = k.as_str().unwrap();
        if f == "version" { continue; }
        for c in cases.as_sequence().unwrap() {
            let name = c["name"].as_str().unwrap();
            let got = std::panic::catch_unwind(|| run(f, &c["input"])).unwrap_or(Err("panic".into()));
            let ok = if c.get("error").is_some() { got.is_err() } else { got.as_ref().ok() == c.get("output") };
            if ok { pass += 1 } else { fail += 1; println!("DIFF {f}: {name}\n   got: {:?}", got.map(|v| serde_yaml::to_string(&v).unwrap().replace('\n', " "))); }
        }
    }
    println!("pass {pass} fail {fail}");
}
