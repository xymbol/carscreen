//! Plays every scenario in libs/bluetooth/replay.yaml as the head unit over
//! an in-memory byte stream, through the phone's real link layer.
//!
//! Runs on tokio's paused clock: timers fire as soon as every task is idle,
//! so the one-second quiet window and the acknowledgement timers cost no
//! real time.

use std::collections::VecDeque;
use std::sync::{Mutex, Once};
use std::time::Duration;

use carplay_bluetooth::{ExchangeEvent, Order, PhoneIdentity, RunError, WifiDetails, run_link};
use iap2::{DETECT, Flag, Flags, Frame, Message, Packet, Param};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout};

#[derive(Deserialize)]
struct Replay {
    bluetooth_address: String,
    scenarios: Vec<Scenario>,
}

#[derive(Deserialize)]
struct Scenario {
    name: String,
    order: String,
    syn: String,
    control_session_id: u8,
    steps: Vec<Step>,
    result: Option<Expected>,
}

#[derive(Deserialize)]
struct Step {
    send: Option<SendMessage>,
    expect: Option<ExpectMessage>,
}

#[derive(Deserialize)]
struct SendMessage {
    id: String,
    params: Vec<SendParam>,
}

#[derive(Deserialize)]
struct SendParam {
    id: u16,
    data: String,
}

#[derive(Deserialize)]
struct ExpectMessage {
    id: String,
    params: Vec<ExpectParam>,
}

#[derive(Deserialize)]
struct ExpectParam {
    id: u16,
    data: Option<String>,
    length: Option<usize>,
    kind: Option<String>,
}

#[derive(Deserialize, Debug, PartialEq)]
struct Expected {
    ssid: String,
    passphrase: Option<String>,
    channel: Option<u8>,
    ipv6: Option<String>,
    port: Option<u32>,
    homekit_id: Option<String>,
}

impl From<&WifiDetails> for Expected {
    fn from(d: &WifiDetails) -> Self {
        Self {
            ssid: d.ssid.clone(),
            passphrase: d.passphrase.clone(),
            channel: d.channel,
            ipv6: d.ipv6.clone(),
            port: d.port,
            homekit_id: d.homekit_id.clone(),
        }
    }
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex {s:?}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn message_id(s: &str) -> u16 {
    assert_eq!(s.len(), 4, "message id {s:?}");
    u16::from_str_radix(s, 16).expect("message id")
}

/// The head unit's SYN sequence number.
const HU_SYN_SEQ: u8 = 0x2b;
/// How long the head unit waits for anything from the phone before failing.
const PATIENCE: Duration = Duration::from_secs(5);

/// The scripted head unit's link layer.
struct HeadUnit {
    io: DuplexStream,
    rx: Vec<u8>,
    closed: bool,
    control_session: u8,
    cumulative_ack_timeout: Duration,
    seq: u8,
    /// Last data sequence number received from the phone.
    phone_seq: u8,
    /// The head unit's packet the phone has not acknowledged yet.
    unacked: Option<u8>,
    inbox: VecDeque<Message>,
    detects: usize,
    syn_ack: Option<Packet>,
}

impl HeadUnit {
    fn new(io: DuplexStream, control_session: u8, cumulative_ack_timeout: Duration) -> Self {
        Self {
            io,
            rx: Vec::new(),
            closed: false,
            control_session,
            cumulative_ack_timeout,
            seq: HU_SYN_SEQ,
            phone_seq: 0,
            unacked: None,
            inbox: VecDeque::new(),
            detects: 0,
            syn_ack: None,
        }
    }

    async fn write_packet(&mut self, packet: &Packet) {
        let bytes = iap2::encode_packet(packet).unwrap();
        self.io.write_all(&bytes).await.unwrap();
    }

    /// Reads once, waiting until `deadline`. Returns false on timeout or EOF.
    async fn pump(&mut self, deadline: Instant) -> bool {
        if self.closed {
            return false;
        }
        let mut buf = [0u8; 4096];
        let n = match tokio::time::timeout_at(deadline, self.io.read(&mut buf)).await {
            Err(_) => return false,
            Ok(Ok(0)) | Ok(Err(_)) => {
                self.closed = true;
                return false;
            }
            Ok(Ok(n)) => n,
        };
        self.rx.extend_from_slice(&buf[..n]);
        let split = iap2::split_stream(&self.rx).expect("phone sent bad framing");
        assert_eq!(split.skipped, 0, "phone sent garbage");
        self.rx = split.rest;
        for frame in split.frames {
            match frame {
                Frame::Detect => self.detects += 1,
                Frame::Packet(packet) => self.on_packet(packet).await,
            }
        }
        true
    }

    async fn on_packet(&mut self, packet: Packet) {
        if packet.control.contains(Flag::Syn) {
            assert!(packet.control.contains(Flag::Ack), "phone sent a bare SYN");
            self.syn_ack = Some(packet);
            return;
        }
        assert!(
            packet.control.contains(Flag::Ack),
            "phone packet without ack: {packet:?}"
        );
        if self.unacked == Some(packet.ack) {
            self.unacked = None;
        }
        if packet.payload.is_empty() {
            assert_eq!(
                packet.seq, self.phone_seq,
                "a bare ack must reuse the last data seq"
            );
            assert_eq!(packet.session_id, 0, "a bare ack is link-only");
            return;
        }
        assert_eq!(
            packet.seq,
            self.phone_seq.wrapping_add(1),
            "phone data out of sequence (retransmission?)"
        );
        assert_eq!(packet.session_id, self.control_session, "wrong session");
        self.phone_seq = packet.seq;
        self.inbox
            .extend(iap2::decode_messages(&packet.payload).expect("phone payload"));
        let ack = Packet {
            control: Flags::empty().with(Flag::Ack),
            seq: self.seq,
            ack: packet.seq,
            session_id: 0,
            payload: Vec::new(),
        };
        self.write_packet(&ack).await;
    }

    async fn handshake(&mut self, syn: &[u8]) {
        self.io.write_all(&DETECT).await.unwrap();
        let deadline = Instant::now() + PATIENCE;
        while self.detects == 0 {
            assert!(self.pump(deadline).await, "no detect answer");
        }
        let packet = Packet {
            control: Flags::empty().with(Flag::Syn),
            seq: HU_SYN_SEQ,
            ack: 0,
            session_id: 0,
            payload: syn.to_vec(),
        };
        self.write_packet(&packet).await;
        while self.syn_ack.is_none() {
            assert!(self.pump(deadline).await, "no SYN+ACK");
        }
        let syn_ack = self.syn_ack.clone().unwrap();
        assert_eq!(syn_ack.payload, syn, "SYN parameters must be echoed");
        assert_eq!(syn_ack.ack, HU_SYN_SEQ);
        assert_eq!(syn_ack.session_id, 0);
        self.phone_seq = syn_ack.seq;
        let ack = Packet {
            control: Flags::empty().with(Flag::Ack),
            seq: self.seq,
            ack: syn_ack.seq,
            session_id: 0,
            payload: Vec::new(),
        };
        self.write_packet(&ack).await;
    }

    /// Waits for the phone to acknowledge the head unit's last packet, as
    /// `max_outstanding` 1 requires, within the cumulative ack timeout.
    async fn await_ack(&mut self) {
        let deadline = Instant::now() + self.cumulative_ack_timeout;
        while self.unacked.is_some() {
            assert!(
                self.pump(deadline).await,
                "phone did not acknowledge within the cumulative ack timeout"
            );
        }
    }

    async fn send(&mut self, message: &Message) {
        self.await_ack().await;
        self.seq = self.seq.wrapping_add(1);
        let packet = Packet {
            control: Flags::empty().with(Flag::Ack),
            seq: self.seq,
            ack: self.phone_seq,
            session_id: self.control_session,
            payload: iap2::encode_message(message).unwrap(),
        };
        self.unacked = Some(self.seq);
        self.write_packet(&packet).await;
    }

    async fn next_message(&mut self) -> Message {
        let deadline = Instant::now() + PATIENCE;
        while self.inbox.is_empty() {
            assert!(self.pump(deadline).await, "phone sent no control message");
        }
        self.inbox.pop_front().unwrap()
    }

    /// Pumps for `window`, returning any control messages the phone sent.
    async fn quiet(&mut self, window: Duration) -> Vec<Message> {
        let deadline = Instant::now() + window;
        while Instant::now() < deadline && self.pump(deadline).await {}
        self.inbox.drain(..).collect()
    }
}

fn check_expect(step: usize, expect: &ExpectMessage, got: &Message) {
    let id = message_id(&expect.id);
    assert_eq!(got.id, id, "step {step}: message id {:04x}", got.id);
    assert_eq!(
        got.params.len(),
        expect.params.len(),
        "step {step}: params of {:04x}: {:?}",
        got.id,
        got.params
    );
    for (want, have) in expect.params.iter().zip(&got.params) {
        assert_eq!(have.id, want.id, "step {step}: param id");
        if let Some(data) = &want.data {
            assert_eq!(
                have.data,
                unhex(data),
                "step {step}: param {} data",
                want.id
            );
        }
        if let Some(length) = want.length {
            assert_eq!(
                have.data.len(),
                length,
                "step {step}: param {} length",
                want.id
            );
        }
        if let Some(kind) = &want.kind {
            assert_eq!(kind, "string", "unknown kind");
            assert_eq!(
                have.data.last(),
                Some(&0),
                "step {step}: string not terminated"
            );
            iap2::decode_string(&have.data).expect("valid string");
        }
    }
}

/// Everything the phone logs at info level, across all scenarios.
static LOGS: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct LogWriter;

impl std::io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        LOGS.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn capture_logs() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer(|| LogWriter)
            .init();
    });
}

fn logs() -> String {
    String::from_utf8_lossy(&LOGS.lock().unwrap()).into_owned()
}

async fn play(address: &str, scenario: &Scenario) {
    capture_logs();
    let syn = unhex(&scenario.syn);
    let params = iap2::decode_syn(&syn).unwrap();
    let (phone_io, hu_io) = tokio::io::duplex(1 << 16);
    let identity = PhoneIdentity::new("Test Laptop", address).unwrap();
    let order: Order = scenario.order.parse().expect("scenario order");
    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let phone = tokio::spawn(run_link(phone_io, identity, order, events_tx));

    let mut hu = HeadUnit::new(
        hu_io,
        scenario.control_session_id,
        Duration::from_millis(params.cumulative_ack_timeout_ms.into()),
    );
    hu.handshake(&syn).await;

    for (i, step) in scenario.steps.iter().enumerate() {
        match (&step.send, &step.expect) {
            (Some(send), None) => {
                let message = Message {
                    id: message_id(&send.id),
                    params: send
                        .params
                        .iter()
                        .map(|p| Param::new(p.id, unhex(&p.data)))
                        .collect(),
                };
                hu.send(&message).await;
            }
            (None, Some(expect)) => {
                let got = hu.next_message().await;
                check_expect(i, expect, &got);
            }
            _ => panic!("step {i} must be exactly one of send or expect"),
        }
    }
    hu.await_ack().await;
    let extra = hu.quiet(Duration::from_secs(1)).await;
    assert!(
        extra.is_empty(),
        "phone sent more after the last step: {extra:?}"
    );

    // End the conversation: the phone sees EOF.
    let closed_by_phone = hu.closed;
    drop(hu);
    let outcome = timeout(PATIENCE, phone)
        .await
        .expect("phone stops")
        .unwrap();

    let mut wifi = Vec::new();
    while let Ok(event) = events_rx.try_recv() {
        if let ExchangeEvent::Wifi(details) = event {
            wifi.push(Expected::from(&details));
        }
    }
    let logs = logs();
    assert!(logs.contains("iAP2 packet"), "packets are logged");
    if let Some(passphrase) = scenario.result.as_ref().and_then(|r| r.passphrase.as_ref()) {
        let hex: String = passphrase.bytes().map(|b| format!("{b:02x}")).collect();
        assert!(!logs.contains(passphrase.as_str()), "passphrase logged");
        assert!(!logs.contains(&hex), "passphrase logged as hex");
    }

    match &scenario.result {
        Some(expected) => {
            assert_eq!(wifi.len(), 1, "exactly one Wi-Fi report");
            assert_eq!(&wifi[0], expected);
            assert!(!closed_by_phone, "phone must keep the link up");
            assert!(outcome.is_ok(), "{outcome:?}");
        }
        None => {
            assert!(wifi.is_empty(), "no Wi-Fi report expected: {wifi:?}");
            assert!(
                matches!(outcome, Err(RunError::Exchange(_))),
                "phone must stop: {outcome:?}"
            );
        }
    }
}

fn load() -> Replay {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../libs/bluetooth/replay.yaml"
    ))
    .expect("replay.yaml");
    serde_yaml::from_str(&text).expect("parse replay.yaml")
}

async fn play_scenario(index: usize, name_start: &str) {
    let replay = load();
    let scenario = &replay.scenarios[index];
    assert!(
        scenario.name.starts_with(name_start),
        "scenario {index} is {:?}",
        scenario.name
    );
    play(&replay.bluetooth_address, scenario).await;
}

#[test]
fn replay_has_five_scenarios() {
    assert_eq!(load().scenarios.len(), 5);
}

#[tokio::test(start_paused = true)]
async fn auth_first_peugeot_syn_carplay_start_session() {
    play_scenario(0, "auth first").await;
    let logs = logs();
    for wanted in [
        "direction=\"tx\" flags=\"ack\"",
        "session=10",
        "messages=aa00[0]",
        "messages=4301[1,2,3,4,5]",
    ] {
        assert!(logs.contains(wanted), "{wanted} not logged");
    }
}

#[tokio::test(start_paused = true)]
async fn modern_head_unit_ecc_carplay_start_session() {
    play_scenario(1, "modern head unit").await;
}

#[tokio::test(start_paused = true)]
async fn rsa_certificate_gets_a_20_byte_challenge() {
    play_scenario(2, "RSA certificate").await;
}

#[tokio::test(start_paused = true)]
async fn older_head_unit_flat_wifi_details() {
    play_scenario(3, "older head unit").await;
}

#[tokio::test(start_paused = true)]
async fn empty_signature_stops_before_authentication_succeeded() {
    play_scenario(4, "empty signature").await;
}
