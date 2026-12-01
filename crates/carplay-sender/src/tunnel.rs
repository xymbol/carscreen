//! The iAP2 tunnel inside the AirPlay session (libs/session "iAP2 tunnel"):
//! the head unit's `iAPSendMessage` bytes feed the same link and exchange
//! that run over Bluetooth, and each outgoing link packet goes back as one
//! `iAPSendMessage` command.

use carplay_bluetooth::{ExchangeEvent, ExchangeOptions, Order, PhoneIdentity, run_exchange};
use iap2::{DETECT, Frame};
use plist::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tracing::{debug, info, trace, warn};

use crate::plists::dict;

/// What the tunnel asks of the session.
#[derive(Debug)]
pub enum TunnelOut {
    /// One link packet (or the detect answer) for the head unit.
    Packet(Vec<u8>),
    /// Authentication and identification are done.
    Ready,
}

/// The `iAPSendMessage` command carrying `data`.
pub fn iap_send_message(data: &[u8]) -> Value {
    dict([
        ("type", Value::String("iAPSendMessage".into())),
        ("params", dict([("data", Value::Data(data.to_vec()))])),
    ])
}

/// The `disableBluetooth` command for the phone's Bluetooth address.
pub fn disable_bluetooth(device_id: &str) -> Value {
    dict([
        ("type", Value::String("disableBluetooth".into())),
        (
            "params",
            dict([("deviceID", Value::String(device_id.to_ascii_uppercase()))]),
        ),
    ])
}

/// What the trace log shows of bytes from the car: the first 15 bytes of an iAP2 packet (link
/// header and message ID) and the length, never the payload, which can carry the car's
/// positions (location messages, NMEA text) into a log testers send. A chunk that does not
/// start a packet shows its length only.
fn loggable(data: &[u8]) -> String {
    if data.starts_with(&[0xff, 0x5a]) {
        format!(
            "{}… ({} bytes)",
            hex::encode(&data[..data.len().min(15)]),
            data.len()
        )
    } else {
        format!("({} bytes)", data.len())
    }
}

fn describe(frame: &Frame) -> String {
    match frame {
        Frame::Detect => "detect".into(),
        Frame::Packet(p) => format!(
            "packet seq={:#04x} ack={:#04x} session={} control={:?} payload={}",
            p.seq,
            p.ack,
            p.session_id,
            p.control,
            p.payload.len()
        ),
    }
}

/// Cuts outgoing link bytes into frames, re-encoded one per command.
fn frames_out(buf: &mut Vec<u8>) -> Vec<(Frame, Vec<u8>)> {
    let split = match iap2::split_stream(buf) {
        Ok(split) => split,
        Err(e) => {
            warn!("tunnel: unsplittable outgoing bytes dropped: {e}");
            buf.clear();
            return Vec::new();
        }
    };
    *buf = split.rest;
    split
        .frames
        .into_iter()
        .filter_map(|frame| {
            let bytes = match &frame {
                Frame::Detect => DETECT.to_vec(),
                Frame::Packet(p) => iap2::encode_packet(p).ok()?,
            };
            Some((frame, bytes))
        })
        .collect()
}

/// Runs the tunnel until the exchange ends or the session drops `inbound`.
/// Problems are logged; the session goes on without the tunnel.
pub async fn run(
    identity: PhoneIdentity,
    order: Order,
    mut inbound: UnboundedReceiver<Vec<u8>>,
    out: UnboundedSender<TunnelOut>,
) {
    let (phone_io, bridge) = tokio::io::duplex(64 * 1024);
    let (events_tx, mut events) = unbounded_channel();
    // Field fact (AGENTS.md, Peugeot): the plain `aa00` certificate request.
    let options = ExchangeOptions::tunnel(order, true);
    let mut exchange = tokio::spawn(run_exchange(phone_io, identity, options, events_tx));
    let (mut reader, mut writer) = tokio::io::split(bridge);
    let mut pending = Vec::new();
    let mut chunk = vec![0u8; 16 * 1024];
    let (mut received, mut sent) = (0u64, 0u64);
    info!(%order, "tunnel: waiting for the head unit's iAPSendMessage");
    // Field experiment (Toyota): some head units wait for the phone to open the
    // tunnel. If nothing arrives within 3 s, send the detect sequence ourselves,
    // once a second, up to 10 times (CARPLAY_TUNNEL_DETECT=0 turns this off).
    let initiate = std::env::var_os("CARPLAY_TUNNEL_DETECT").is_none_or(|v| v != "0");
    let mut detect_timer = tokio::time::interval_at(
        tokio::time::Instant::now() + std::time::Duration::from_secs(3),
        std::time::Duration::from_secs(1),
    );
    let mut detects_sent = 0u32;
    loop {
        tokio::select! {
            _ = detect_timer.tick(), if initiate && received == 0 && detects_sent < 10 => {
                detects_sent += 1;
                info!(n = detects_sent, "tunnel: no iAPSendMessage yet; sending detect");
                if out.send(TunnelOut::Packet(DETECT.to_vec())).is_err() {
                    return;
                }
            }
            data = inbound.recv() => {
                let Some(data) = data else { break };
                received += 1;
                if received == 1 {
                    info!(bytes = data.len(), "tunnel: first iAPSendMessage from the head unit");
                }
                trace!(n = received, data = %loggable(&data), "tunnel: in");
                if writer.write_all(&data).await.is_err() {
                    break;
                }
            }
            read = reader.read(&mut chunk) => {
                let n = match read {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                pending.extend_from_slice(&chunk[..n]);
                for (frame, bytes) in frames_out(&mut pending) {
                    sent += 1;
                    debug!(n = sent, "tunnel: out {}", describe(&frame));
                    trace!(n = sent, data = %hex::encode(&bytes), "tunnel: out");
                    if out.send(TunnelOut::Packet(bytes)).is_err() {
                        return;
                    }
                }
            }
            event = events.recv() => {
                match event {
                    Some(ExchangeEvent::TunnelReady) => {
                        info!("tunnel: authentication and identification done");
                        let _ = out.send(TunnelOut::Ready);
                    }
                    Some(ExchangeEvent::Location(sentences)) => {
                        crate::app_events::nmea(&sentences);
                    }
                    Some(other) => info!(?other, "tunnel: exchange"),
                    None => {}
                }
            }
            result = &mut exchange => {
                match result {
                    Ok(Ok(())) => info!("tunnel: link ended"),
                    Ok(Err(e)) => warn!("tunnel: link stopped: {e}"),
                    Err(e) => warn!("tunnel: exchange task failed: {e}"),
                }
                // Flush what the exchange wrote last.
                while let Ok(Ok(n)) = tokio::time::timeout(
                    std::time::Duration::from_millis(50),
                    reader.read(&mut chunk),
                ).await {
                    if n == 0 {
                        break;
                    }
                    pending.extend_from_slice(&chunk[..n]);
                }
                for (_, bytes) in frames_out(&mut pending) {
                    let _ = out.send(TunnelOut::Packet(bytes));
                }
                return;
            }
        }
    }
    exchange.abort();
    info!(received, sent, "tunnel: closed");
}

#[cfg(test)]
mod tests {
    use super::*;
    use iap2::{Flag, Flags, Packet};

    #[test]
    fn locations_stay_out_of_the_trace_log() {
        let location =
            hex::decode("ff5a00644008a90a484040005afffb00540000244750524d432c3232").unwrap();
        assert_eq!(
            loggable(&location),
            "ff5a00644008a90a484040005afffb… (28 bytes)"
        );
        assert_eq!(loggable(b"5.1,N,058*1A\r\n$GPGGA,1"), "(22 bytes)");
        assert_eq!(loggable(&[0xff, 0x5a, 0x00, 0x08]), "ff5a0008… (4 bytes)");
    }

    #[test]
    fn splits_outgoing_bytes_into_frames() {
        let packet = Packet {
            control: Flags::empty().with(Flag::Ack),
            seq: 1,
            ack: 2,
            session_id: 0,
            payload: vec![],
        };
        let encoded = iap2::encode_packet(&packet).unwrap();
        let mut buf = [DETECT.as_slice(), &encoded, &encoded[..3]].concat();
        let frames = frames_out(&mut buf);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].1, DETECT);
        assert_eq!(frames[1].1, encoded);
        assert_eq!(buf, encoded[..3]);
    }

    #[tokio::test]
    async fn answers_the_detect_sequence() {
        let (in_tx, in_rx) = unbounded_channel();
        let (out_tx, mut out_rx) = unbounded_channel();
        let identity = PhoneIdentity::new("test", "02:11:22:33:44:55").unwrap();
        let task = tokio::spawn(run(identity, Order::AuthFirst, in_rx, out_tx));
        in_tx.send(DETECT.to_vec()).unwrap();
        match out_rx.recv().await {
            Some(TunnelOut::Packet(bytes)) => assert_eq!(bytes, DETECT),
            other => panic!("{other:?}"),
        }
        drop(in_tx);
        task.await.unwrap();
    }

    #[test]
    fn commands() {
        let d = disable_bluetooth("02:11:22:33:44:55");
        let params = d.as_dictionary().unwrap()["params"]
            .as_dictionary()
            .unwrap();
        assert_eq!(params["deviceID"].as_string(), Some("02:11:22:33:44:55"));
        let m = iap_send_message(&DETECT);
        let params = m.as_dictionary().unwrap()["params"]
            .as_dictionary()
            .unwrap();
        assert_eq!(params["data"].as_data(), Some(&DETECT[..]));
    }
}
