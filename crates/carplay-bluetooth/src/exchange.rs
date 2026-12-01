//! The iAP2 exchange on the control session, without I/O: identification,
//! authentication, CarPlay start and the car's Wi-Fi details
//! (libs/bluetooth "The iAP2 exchange" steps 3 to 7), in either order.

use std::sync::OnceLock;
use std::time::Duration;

use iap2::{Message, Param, decode_group, decode_string, decode_uint, decode_uint16_list};
use rand::RngCore;
use tokio::time::Instant;

use crate::order::Order;

pub const START_IDENTIFICATION: u16 = 0x1d00;
pub const IDENTIFICATION_INFORMATION: u16 = 0x1d01;
pub const IDENTIFICATION_ACCEPTED: u16 = 0x1d02;
pub const REQUEST_AUTHENTICATION_CERTIFICATE: u16 = 0xaa00;
pub const AUTHENTICATION_CERTIFICATE: u16 = 0xaa01;
pub const REQUEST_AUTHENTICATION_CHALLENGE_RESPONSE: u16 = 0xaa02;
pub const AUTHENTICATION_RESPONSE: u16 = 0xaa03;
pub const AUTHENTICATION_SUCCEEDED: u16 = 0xaa05;
pub const ACCESSORY_AUTHENTICATION_SERIAL_NUMBER: u16 = 0xaa06;
pub const DEVICE_INFORMATION_UPDATE: u16 = 0x4e09;
pub const DEVICE_LANGUAGE_UPDATE: u16 = 0x4e0a;
pub const DEVICE_TIME_UPDATE: u16 = 0x4e0b;
pub const DEVICE_UUID_UPDATE: u16 = 0x4e0c;
pub const WIRELESS_CARPLAY_UPDATE: u16 = 0x4e0d;
pub const DEVICE_TRANSPORT_IDENTIFIER: u16 = 0x4e0e;
pub const CARPLAY_AVAILABILITY: u16 = 0x4300;
pub const CARPLAY_START_SESSION: u16 = 0x4301;
pub const REQUEST_ACCESSORY_WIFI_CONFIGURATION: u16 = 0x5702;
pub const ACCESSORY_WIFI_CONFIGURATION: u16 = 0x5703;
pub const START_CALL_STATE_UPDATES: u16 = 0x4154;
pub const CALL_STATE_UPDATE: u16 = 0x4155;
pub const STOP_CALL_STATE_UPDATES: u16 = 0x4156;
pub const START_COMMUNICATIONS_UPDATES: u16 = 0x4157;
pub const COMMUNICATIONS_UPDATE: u16 = 0x4158;
pub const STOP_COMMUNICATIONS_UPDATES: u16 = 0x4159;
pub const START_LIST_UPDATES: u16 = 0x4170;
pub const LIST_UPDATE: u16 = 0x4171;
pub const STOP_LIST_UPDATES: u16 = 0x4172;
pub const START_NOW_PLAYING_UPDATES: u16 = 0x5000;
pub const NOW_PLAYING_UPDATE: u16 = 0x5001;
pub const STOP_NOW_PLAYING_UPDATES: u16 = 0x5002;
pub const START_MEDIA_LIBRARY_INFORMATION: u16 = 0x4c00;
pub const MEDIA_LIBRARY_INFORMATION: u16 = 0x4c01;
pub const START_MEDIA_LIBRARY_UPDATES: u16 = 0x4c03;
pub const START_LOCATION_INFORMATION: u16 = 0xfffa;
pub const LOCATION_INFORMATION: u16 = 0xfffb;

/// App name reported in NowPlayingUpdate, and carrier name in
/// CommunicationsUpdate.
const NOW_PLAYING_APP: &str = "Laptop";
const NOW_PLAYING_TITLE: &str = "Laptop audio";
const NOW_PLAYING_ARTIST: &str = "carscreen";
const CARRIER_NAME: &str = "Laptop";
const NOW_PLAYING_REPEAT: Duration = Duration::from_secs(1);
const MACHINE_ID: &str = "/etc/machine-id";

/// IdentificationInformation parameter with the head unit's name.
const IDENT_NAME: u16 = 0;
/// IdentificationInformation parameter listing the message ids the head unit
/// accepts from the device ("messages received from device").
const IDENT_RECEIVED_FROM_DEVICE: u16 = 7;
/// IdentificationInformation parameter listing the message ids the head unit
/// sends to the device ("messages sent by accessory").
const IDENT_SENT_BY_ACCESSORY: u16 = 6;

/// DER prefix of the elliptic-curve OIDs (1.2.840.10045).
const EC_OID_PREFIX: [u8; 5] = [0x2a, 0x86, 0x48, 0xce, 0x3d];

/// AirPlay port when the head unit names none.
pub const DEFAULT_AIRPLAY_PORT: u32 = 7000;

/// What the phone says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneIdentity {
    /// Sent in DeviceInformationUpdate.
    pub name: String,
    /// The adapter's real address, `AA:BB:CC:DD:EE:FF`.
    pub bluetooth_address: String,
}

impl PhoneIdentity {
    /// Checks the address is six colon-separated hex bytes and not all zero,
    /// since head units compare it on every connection.
    pub fn new(name: impl Into<String>, bluetooth_address: &str) -> Result<Self, ExchangeError> {
        let parts: Vec<&str> = bluetooth_address.split(':').collect();
        let valid = parts.len() == 6
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()));
        if !valid || parts.iter().all(|p| *p == "00") {
            return Err(ExchangeError::BadAddress(bluetooth_address.to_owned()));
        }
        Ok(Self {
            name: name.into(),
            bluetooth_address: bluetooth_address.to_ascii_uppercase(),
        })
    }
}

/// The car's Wi-Fi and AirPlay details, libs/session's input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiDetails {
    pub ssid: String,
    pub passphrase: Option<String>,
    pub channel: Option<u8>,
    /// The AirPlay receiver's IPv6 link-local address.
    pub ipv6: Option<String>,
    /// The AirPlay port as given; see [`WifiDetails::airplay_port`].
    pub port: Option<u32>,
    pub homekit_id: Option<String>,
}

impl WifiDetails {
    pub fn airplay_port(&self) -> u32 {
        self.port.unwrap_or(DEFAULT_AIRPLAY_PORT)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExchangeError {
    #[error("the car sent an empty authentication signature")]
    EmptySignature,
    #[error("message {0:#06x} has no SSID")]
    NoSsid(u16),
    #[error("message {id:#06x}: {reason}")]
    Malformed { id: u16, reason: String },
    #[error("{0:?} is not a usable Bluetooth address")]
    BadAddress(String),
}

/// Progress worth telling the user about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExchangeEvent {
    Identified {
        head_unit: String,
    },
    Authenticated,
    Wifi(WifiDetails),
    /// Tunnel mode only: authentication and identification are both done.
    TunnelReady,
    /// Tunnel mode only: the NMEA sentences of one LocationInformation, in
    /// order (libs/bluetooth "Location over the tunnel").
    Location(Vec<String>),
}

/// What the phone sends once the tunnel exchange is done: device updates and
/// answers to the head unit's subscriptions (libs/bluetooth "After the tunnel
/// exchange").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Answers {
    #[default]
    Off,
    /// Now playing reports nothing playing.
    Stopped,
    /// Now playing reports playback, repeated every second.
    Playing,
}

impl Answers {
    /// From the `CARPLAY_IAP2_ANSWERS` field switch, read once per process.
    pub fn from_env() -> Self {
        static ANSWERS: OnceLock<Answers> = OnceLock::new();
        *ANSWERS.get_or_init(|| {
            let value = std::env::var("CARPLAY_IAP2_ANSWERS").ok();
            Self::parse(value.as_deref()).unwrap_or_else(|other| {
                tracing::warn!(value = %other, "CARPLAY_IAP2_ANSWERS not understood, answers off");
                Answers::Off
            })
        })
    }

    /// Unset or empty is off; an unknown value comes back as the error.
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None | Some("") => Ok(Answers::Off),
            Some("1" | "stopped") => Ok(Answers::Stopped),
            Some("playing") => Ok(Answers::Playing),
            Some(other) => Err(other.to_owned()),
        }
    }
}

/// How the phone runs the exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExchangeOptions {
    pub order: Order,
    /// Ask for the certificate with a plain RequestAuthenticationCertificate
    /// (`aa00` with no parameter) instead of asking for the serial first.
    pub plain_certificate_request: bool,
    /// Over the iAP2 tunnel inside the AirPlay session (libs/bluetooth "One
    /// exchange, two transports"): only authentication and identification
    /// run; no CarPlay start, Wi-Fi request or updates.
    pub tunnel: bool,
    /// Tunnel only: answers to the head unit's subscriptions.
    pub answers: Answers,
    /// Tunnel only: ask the head unit for its location.
    pub location: bool,
}

impl ExchangeOptions {
    /// Over Bluetooth, with the plain certificate request taken from the
    /// `CARPLAY_IAP2_PLAIN_CERT_REQUEST` field-test switch.
    pub fn bluetooth(order: Order) -> Self {
        Self {
            order,
            plain_certificate_request: std::env::var_os("CARPLAY_IAP2_PLAIN_CERT_REQUEST")
                .is_some(),
            tunnel: false,
            answers: Answers::Off,
            location: false,
        }
    }

    /// Over the AirPlay tunnel, with the answers taken from the
    /// `CARPLAY_IAP2_ANSWERS` field switch.
    pub fn tunnel(order: Order, plain_certificate_request: bool) -> Self {
        Self {
            order,
            plain_certificate_request,
            tunnel: true,
            answers: Answers::from_env(),
            location: std::env::var_os("CARPLAY_LOCATION").is_some_and(|v| v == "1"),
        }
    }
}

/// What to do after a message: messages to send, in order, and maybe an event.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Reaction {
    pub send: Vec<Message>,
    pub event: Option<ExchangeEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Identification,
    Serial,
    Certificate,
    Response,
    Wifi,
    Done,
}

/// Local time for DeviceTimeUpdate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceTime {
    pub unix_seconds: u64,
    pub utc_offset_minutes: i16,
    pub dst: bool,
}

impl DeviceTime {
    pub fn now() -> Self {
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let t = unix as libc::time_t;
        // SAFETY: localtime_r writes into the zeroed tm we own.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let ok = !unsafe { libc::localtime_r(&t, &mut tm) }.is_null();
        let (offset, dst) = if ok {
            ((tm.tm_gmtoff / 60) as i16, tm.tm_isdst > 0)
        } else {
            (0, false)
        };
        Self {
            unix_seconds: unix,
            utc_offset_minutes: offset,
            dst,
        }
    }
}

/// The phone's side of the exchange.
pub struct Exchange {
    identity: PhoneIdentity,
    order: Order,
    plain_certificate_request: bool,
    tunnel: bool,
    state: State,
    accepted: Vec<u16>,
    early_updates_forced: bool,
    clock: Box<dyn Fn() -> DeviceTime + Send>,
    answers: Answers,
    /// Parameter 1 of DeviceTransportIdentifierNotification over the tunnel.
    device_identifier: String,
    /// When the tunnel's first NowPlayingUpdate went out while `playing`;
    /// the elapsed time counts from here, across later subscriptions.
    now_playing_started: Option<Instant>,
    /// The next once-a-second NowPlayingUpdate, while repeats run.
    now_playing_next: Option<Instant>,
    /// Ask for location once the tunnel exchange is done.
    location: bool,
    /// LocationInformation messages received.
    locations: u64,
}

impl std::fmt::Debug for Exchange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Exchange")
            .field("identity", &self.identity)
            .field("order", &self.order)
            .field("tunnel", &self.tunnel)
            .field("state", &self.state)
            .field("accepted", &self.accepted)
            .finish_non_exhaustive()
    }
}

fn msg(id: u16, params: Vec<Param>) -> Message {
    Message { id, params }
}

fn param(message: &Message, id: u16) -> Option<&[u8]> {
    message
        .params
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.data.as_slice())
}

fn string_param(params: &[Param], id: u16) -> Option<String> {
    let data = &params.iter().find(|p| p.id == id)?.data;
    match decode_string(data) {
        Ok(s) => Some(s),
        Err(err) => {
            tracing::warn!(id, %err, "ignoring a parameter that is not a string");
            None
        }
    }
}

fn uint_param(params: &[Param], id: u16) -> Option<u64> {
    let data = &params.iter().find(|p| p.id == id)?.data;
    match decode_uint(data) {
        Ok(v) => Some(v),
        Err(err) => {
            tracing::warn!(id, %err, "ignoring a parameter that is not an integer");
            None
        }
    }
}

fn group(params: Vec<Param>) -> Vec<u8> {
    iap2::encode_group(&params).expect("small fixed group")
}

impl Exchange {
    /// Over Bluetooth; see [`ExchangeOptions::bluetooth`].
    pub fn new(identity: PhoneIdentity, order: Order) -> Self {
        Self::with_options(identity, ExchangeOptions::bluetooth(order))
    }

    pub fn with_options(identity: PhoneIdentity, options: ExchangeOptions) -> Self {
        Self::with_options_and_clock(identity, options, DeviceTime::now)
    }

    pub fn with_clock(
        identity: PhoneIdentity,
        order: Order,
        clock: impl Fn() -> DeviceTime + Send + 'static,
    ) -> Self {
        Self::with_options_and_clock(identity, ExchangeOptions::bluetooth(order), clock)
    }

    pub fn with_options_and_clock(
        identity: PhoneIdentity,
        options: ExchangeOptions,
        clock: impl Fn() -> DeviceTime + Send + 'static,
    ) -> Self {
        Self {
            device_identifier: if options.tunnel && options.answers != Answers::Off {
                device_identifier(&identity.bluetooth_address)
            } else {
                String::new()
            },
            identity,
            order: options.order,
            plain_certificate_request: options.plain_certificate_request,
            tunnel: options.tunnel,
            state: State::Identification,
            accepted: Vec::new(),
            early_updates_forced: false,
            clock: Box::new(clock),
            answers: if options.tunnel {
                options.answers
            } else {
                Answers::Off
            },
            now_playing_started: None,
            now_playing_next: None,
            location: options.tunnel && options.location,
            locations: 0,
        }
    }

    /// True once the Wi-Fi details have been reported, or in tunnel mode
    /// once authentication and identification are done.
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    pub fn order(&self) -> Order {
        self.order
    }

    /// The first message, sent once the link is up.
    pub fn start(&mut self) -> Vec<Message> {
        self.accepted.clear();
        match self.order {
            Order::IdentificationFirst => {
                self.state = State::Identification;
                vec![start_identification()]
            }
            Order::AuthFirst => {
                let first = self.certificate_request();
                vec![first]
            }
        }
    }

    /// RequestAuthenticationCertificate in the configured form, moving to the
    /// state that awaits its answer.
    fn certificate_request(&mut self) -> Message {
        // Field test (2026-11-22, Peugeot): the car acknowledged the serial variant but never
        // answered it; the plain form works.
        if self.plain_certificate_request {
            self.state = State::Certificate;
            msg(REQUEST_AUTHENTICATION_CERTIFICATE, vec![])
        } else {
            self.state = State::Serial;
            request_serial()
        }
    }

    fn accepts(&self, id: u16) -> bool {
        self.accepted.contains(&id)
    }

    /// Handles one message from the head unit. An error means stop.
    pub fn handle(&mut self, message: &Message) -> Result<Reaction, ExchangeError> {
        self.handle_at(message, Instant::now())
    }

    /// [`Exchange::handle`] at a given time, which starts the now playing
    /// repeats.
    pub fn handle_at(
        &mut self,
        message: &Message,
        now: Instant,
    ) -> Result<Reaction, ExchangeError> {
        let mut reaction = Reaction::default();
        if self.state == State::Done && self.answers != Answers::Off {
            let answers = self.answer(message, now);
            if !answers.is_empty() {
                for answer in &answers {
                    tracing::info!(
                        id = format_args!("{:04x}", message.id),
                        with = format_args!("{:04x}", answer.id),
                        "tunnel: answered"
                    );
                }
                reaction.send = answers;
                return Ok(reaction);
            }
        }
        match (self.state, message.id) {
            (State::Identification, IDENTIFICATION_INFORMATION) => {
                let head_unit = string_param(&message.params, IDENT_NAME).unwrap_or_default();
                // Missing, empty or malformed: the head unit accepts none of
                // the optional messages.
                self.accepted = param(message, IDENT_RECEIVED_FROM_DEVICE)
                    .and_then(|data| decode_uint16_list(data).ok())
                    .unwrap_or_default();
                let sends: Vec<String> = param(message, IDENT_SENT_BY_ACCESSORY)
                    .and_then(|data| decode_uint16_list(data).ok())
                    .unwrap_or_default()
                    .iter()
                    .map(|id| format!("{id:04x}"))
                    .collect();
                let params: Vec<String> = message.params.iter().map(|p| p.id.to_string()).collect();
                tracing::info!(%head_unit, accepted = ?self.accepted, sends = %sends.join(","),
                    params = %params.join(","), "identified");
                reaction.send.push(msg(IDENTIFICATION_ACCEPTED, vec![]));
                match self.order {
                    Order::IdentificationFirst => {
                        let request = self.certificate_request();
                        reaction.send.push(request);
                    }
                    Order::AuthFirst if self.tunnel => {
                        self.state = State::Done;
                        reaction.send.extend(self.tunnel_device_updates());
                        reaction.send.extend(self.location_request());
                        reaction.event = Some(ExchangeEvent::TunnelReady);
                        return Ok(reaction);
                    }
                    Order::AuthFirst => {
                        // Step 6 needs the accepted list, so it follows
                        // identification here.
                        reaction.send.extend(self.carplay_start());
                        self.state = State::Wifi;
                    }
                }
                reaction.event = Some(ExchangeEvent::Identified { head_unit });
            }
            (State::Serial, ACCESSORY_AUTHENTICATION_SERIAL_NUMBER) => {
                let serial = string_param(&message.params, 0).unwrap_or_default();
                tracing::info!(%serial, "head unit certificate serial");
                reaction.send = vec![msg(REQUEST_AUTHENTICATION_CERTIFICATE, vec![])];
                self.state = State::Certificate;
            }
            (State::Certificate | State::Serial, AUTHENTICATION_CERTIFICATE) => {
                let cert = param(message, 0).unwrap_or_default();
                let ecc = cert
                    .windows(EC_OID_PREFIX.len())
                    .any(|w| w == EC_OID_PREFIX);
                let mut challenge = vec![0; if ecc { 32 } else { 20 }];
                rand::thread_rng().fill_bytes(&mut challenge);
                tracing::info!(ecc, len = cert.len(), "head unit certificate");
                reaction.send = vec![msg(
                    REQUEST_AUTHENTICATION_CHALLENGE_RESPONSE,
                    vec![Param::new(0, challenge)],
                )];
                self.state = State::Response;
            }
            (State::Response, AUTHENTICATION_RESPONSE) => {
                if param(message, 0).is_none_or(<[u8]>::is_empty) {
                    return Err(ExchangeError::EmptySignature);
                }
                reaction.send.push(msg(AUTHENTICATION_SUCCEEDED, vec![]));
                match self.order {
                    Order::IdentificationFirst if self.tunnel => {
                        self.state = State::Done;
                        reaction.send.extend(self.tunnel_device_updates());
                        reaction.send.extend(self.location_request());
                        reaction.event = Some(ExchangeEvent::TunnelReady);
                        return Ok(reaction);
                    }
                    Order::IdentificationFirst => {
                        reaction.send.extend(self.carplay_start());
                        self.state = State::Wifi;
                    }
                    Order::AuthFirst => {
                        reaction.send.push(start_identification());
                        self.state = State::Identification;
                    }
                }
                reaction.event = Some(ExchangeEvent::Authenticated);
            }
            (State::Wifi, CARPLAY_START_SESSION | ACCESSORY_WIFI_CONFIGURATION) => {
                let details = if message.id == CARPLAY_START_SESSION {
                    parse_start_session(message)?
                } else {
                    parse_wifi_configuration(message)?
                };
                tracing::info!(ssid = %details.ssid, "Wi-Fi details");
                reaction.send = self.after_wifi();
                reaction.event = Some(ExchangeEvent::Wifi(details));
                self.state = State::Done;
            }
            (State::Done, LOCATION_INFORMATION) if self.location => {
                let sentences = nmea_sentences(message);
                self.locations += 1;
                if self.locations == 1 {
                    // Sentence types only: the sentences say where the car is.
                    let kinds: Vec<&str> = sentences
                        .iter()
                        .map(|s| s.split(',').next().unwrap_or_default())
                        .collect();
                    tracing::info!(kinds = %kinds.join(","), "tunnel: first location");
                } else {
                    tracing::trace!(n = self.locations, "tunnel: location");
                }
                if !sentences.is_empty() {
                    reaction.event = Some(ExchangeEvent::Location(sentences));
                }
            }
            (_, id) if self.tunnel => {
                // Parameter ids only: values may hold Wi-Fi passphrases.
                let params: Vec<String> = message.params.iter().map(|p| p.id.to_string()).collect();
                tracing::info!(
                    id = format_args!("{id:04x}"),
                    params = %params.join(","),
                    state = ?self.state,
                    "tunnel: message not handled"
                );
            }
            (_, id) => {
                tracing::debug!(id = format_args!("{id:04x}"), state = ?self.state, "ignored");
            }
        }
        Ok(reaction)
    }

    /// When the next now playing repeat is due, if any.
    pub fn next_repeat(&self) -> Option<Instant> {
        self.now_playing_next
    }

    /// The now playing repeat, once it is due: a NowPlayingUpdate whose
    /// playback group holds only the elapsed time.
    pub fn tick(&mut self, now: Instant) -> Vec<Message> {
        let (Some(started), Some(next)) =
            (self.now_playing_started, self.now_playing_next.as_mut())
        else {
            return Vec::new();
        };
        if now < *next {
            return Vec::new();
        }
        while *next <= now {
            *next += NOW_PLAYING_REPEAT;
        }
        let elapsed = elapsed_ms(now - started);
        tracing::debug!(elapsed, "tunnel: now playing repeat");
        vec![msg(
            NOW_PLAYING_UPDATE,
            vec![Param::new(
                1,
                group(vec![Param::new(1, elapsed.to_be_bytes())]),
            )],
        )]
    }

    /// The answers to a subscription the phone answers, empty for anything
    /// else (Stop messages included), which gets the usual log line.
    fn answer(&mut self, message: &Message, now: Instant) -> Vec<Message> {
        match message.id {
            START_CALL_STATE_UPDATES => vec![msg(CALL_STATE_UPDATE, vec![Param::new(2, [0])])],
            START_COMMUNICATIONS_UPDATES => vec![communications_update()],
            START_LIST_UPDATES => vec![
                msg(
                    LIST_UPDATE,
                    vec![Param::new(0, [1]), Param::new(2, 0u16.to_be_bytes())],
                ),
                msg(
                    LIST_UPDATE,
                    vec![Param::new(5, [1]), Param::new(7, 0u16.to_be_bytes())],
                ),
            ],
            START_NOW_PLAYING_UPDATES => vec![self.start_now_playing(now)],
            START_MEDIA_LIBRARY_INFORMATION => vec![msg(MEDIA_LIBRARY_INFORMATION, vec![])],
            STOP_NOW_PLAYING_UPDATES => {
                if self.now_playing_next.take().is_some() {
                    tracing::debug!("tunnel: now playing repeats stopped");
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn start_now_playing(&mut self, now: Instant) -> Message {
        let playing = self.answers == Answers::Playing;
        let elapsed = if playing {
            let started = *self.now_playing_started.get_or_insert(now);
            self.now_playing_next
                .get_or_insert(now + NOW_PLAYING_REPEAT);
            elapsed_ms(now - started)
        } else {
            0
        };
        now_playing_update(playing, elapsed)
    }

    /// Over the tunnel, once the exchange is done: DeviceUUIDUpdate,
    /// DeviceInformationUpdate, DeviceLanguageUpdate, WirelessCarPlayUpdate
    /// and DeviceTransportIdentifierNotification, each if accepted.
    fn tunnel_device_updates(&self) -> Vec<Message> {
        if self.answers == Answers::Off {
            return Vec::new();
        }
        let updates = [
            self.device_uuid(),
            self.device_information(),
            device_language(),
            wireless_carplay_update(),
            self.tunnel_transport_identifier(),
        ];
        updates
            .into_iter()
            .filter(|m| self.accepts(m.id))
            .inspect(|m| tracing::info!(id = format_args!("{:04x}", m.id), "tunnel: sent"))
            .collect()
    }

    /// StartLocationInformation, if asked for and accepted.
    fn location_request(&self) -> Vec<Message> {
        if !self.location || !self.accepts(START_LOCATION_INFORMATION) {
            return Vec::new();
        }
        tracing::info!("tunnel: location requested");
        vec![start_location_information()]
    }

    /// Over the tunnel the address goes in lower case, with the device
    /// identifier as parameter 1, as the iPhone sends it.
    fn tunnel_transport_identifier(&self) -> Message {
        msg(
            DEVICE_TRANSPORT_IDENTIFIER,
            vec![
                Param::new(
                    0,
                    iap2::encode_string(&self.identity.bluetooth_address.to_ascii_lowercase()),
                ),
                Param::new(1, iap2::encode_string(&self.device_identifier)),
            ],
        )
    }

    fn device_information(&self) -> Message {
        msg(
            DEVICE_INFORMATION_UPDATE,
            vec![Param::new(0, iap2::encode_string(&self.identity.name))],
        )
    }

    /// Step 6: DeviceInformationUpdate if accepted, DeviceTimeUpdate and
    /// DeviceLanguageUpdate if the head unit accepts both, then
    /// CarPlayAvailability or the older Wi-Fi request.
    fn carplay_start(&self) -> Vec<Message> {
        let mut send = Vec::new();
        if self.accepts(DEVICE_INFORMATION_UPDATE) {
            send.push(self.device_information());
        }
        if self.early_updates() {
            if self.accepts(DEVICE_UUID_UPDATE) {
                send.push(self.device_uuid());
            }
            send.push(self.device_time());
            send.push(device_language());
            if self.accepts(WIRELESS_CARPLAY_UPDATE) {
                send.push(wireless_carplay_update());
            }
            if self.accepts(DEVICE_TRANSPORT_IDENTIFIER) {
                send.push(self.device_transport_identifier());
            }
        }
        if self.accepts(CARPLAY_AVAILABILITY) {
            send.push(self.carplay_availability());
        } else {
            send.push(msg(REQUEST_ACCESSORY_WIFI_CONFIGURATION, vec![]));
        }
        send
    }

    fn carplay_availability(&self) -> Message {
        let wired = group(vec![Param::new(0, [0])]);
        let wireless = group(vec![
            Param::new(0, [1]),
            Param::new(1, iap2::encode_string(&self.identity.bluetooth_address)),
        ]);
        msg(
            CARPLAY_AVAILABILITY,
            vec![Param::new(0, wired), Param::new(1, wireless)],
        )
    }

    /// Field experiment (CARPLAY_EARLY_UPDATES=1): time and language go
    /// before the Wi-Fi request when the head unit lists both as accepted.
    /// The Toyota never answered the Wi-Fi request without them.
    fn early_updates(&self) -> bool {
        (self.early_updates_forced
            || std::env::var_os("CARPLAY_EARLY_UPDATES").is_some_and(|v| v == "1"))
            && self.accepts(DEVICE_TIME_UPDATE)
            && self.accepts(DEVICE_LANGUAGE_UPDATE)
    }

    /// A UUID that stays the same for this laptop, built from its Bluetooth
    /// address so nothing new needs storing.
    fn device_uuid(&self) -> Message {
        let hex: String = self
            .identity
            .bluetooth_address
            .chars()
            .filter(char::is_ascii_hexdigit)
            .collect::<String>()
            .to_ascii_uppercase();
        let uuid = format!("00000000-0000-4000-8000-{hex:0>12}");
        msg(
            DEVICE_UUID_UPDATE,
            vec![Param::new(0, iap2::encode_string(&uuid))],
        )
    }

    /// Only the Bluetooth identifier: a wireless phone has no USB one.
    fn device_transport_identifier(&self) -> Message {
        msg(
            DEVICE_TRANSPORT_IDENTIFIER,
            vec![Param::new(
                0,
                iap2::encode_string(&self.identity.bluetooth_address),
            )],
        )
    }

    fn device_time(&self) -> Message {
        let time = (self.clock)();
        msg(
            DEVICE_TIME_UPDATE,
            vec![
                Param::new(0, time.unix_seconds.to_be_bytes()),
                Param::new(1, time.utc_offset_minutes.to_be_bytes()),
                Param::new(2, [u8::from(time.dst)]),
            ],
        )
    }

    fn after_wifi(&self) -> Vec<Message> {
        let mut send = Vec::new();
        if !self.early_updates() {
            send.push(self.device_time());
            send.push(device_language());
        }
        if !(self.early_updates() && self.accepts(WIRELESS_CARPLAY_UPDATE)) {
            send.push(wireless_carplay_update());
        }
        send
    }
}

fn wireless_carplay_update() -> Message {
    msg(WIRELESS_CARPLAY_UPDATE, vec![Param::new(0, [1])])
}

fn device_language() -> Message {
    msg(
        DEVICE_LANGUAGE_UPDATE,
        vec![Param::new(0, iap2::encode_string("en"))],
    )
}

/// The phone's identifier for DeviceTransportIdentifierNotification over the
/// tunnel, the same on every run: see [`device_identifier_from`].
pub fn device_identifier(bluetooth_address: &str) -> String {
    let machine_id = std::fs::read(MACHINE_ID).ok();
    device_identifier_from(machine_id.as_deref(), bluetooth_address)
}

/// 24 upper-case hex digits: the first 12 bytes of SHA-256 of the trimmed
/// machine id, or of the Bluetooth address string when there is none.
pub fn device_identifier_from(machine_id: Option<&[u8]>, bluetooth_address: &str) -> String {
    use sha2::{Digest, Sha256};
    let input = machine_id.map_or(bluetooth_address.as_bytes(), <[u8]>::trim_ascii);
    Sha256::digest(input)[..12]
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

/// CommunicationsUpdate with the iPhone's layout and integer values.
fn communications_update() -> Message {
    let byte = |id: u16, value: u8| Param::new(id, [value]);
    let mut params = vec![
        byte(0, 2),
        byte(1, 5),
        byte(2, 0),
        Param::new(4, iap2::encode_string(CARRIER_NAME)),
    ];
    params.extend([5, 6, 7, 8].map(|id| byte(id, 1)));
    params.extend([9, 10, 11].map(|id| byte(id, 0)));
    params.push(byte(12, 1));
    params.extend((13..=17).map(|id| byte(id, 0)));
    msg(COMMUNICATIONS_UPDATE, params)
}

/// A full NowPlayingUpdate: group 0, the media item, then group 1, the
/// playback state.
fn now_playing_update(playing: bool, elapsed: u32) -> Message {
    let item = group(vec![
        Param::new(0, 1u64.to_be_bytes()),
        Param::new(1, iap2::encode_string(NOW_PLAYING_TITLE)),
        Param::new(4, 0u32.to_be_bytes()),
        Param::new(7, 1u16.to_be_bytes()),
        Param::new(8, 1u16.to_be_bytes()),
        Param::new(12, iap2::encode_string(NOW_PLAYING_ARTIST)),
    ]);
    let playback = group(vec![
        Param::new(0, [u8::from(playing)]),
        Param::new(1, elapsed.to_be_bytes()),
        Param::new(2, 0u32.to_be_bytes()),
        Param::new(3, 1u32.to_be_bytes()),
        Param::new(5, [0]),
        Param::new(6, [0]),
        Param::new(7, iap2::encode_string(NOW_PLAYING_APP)),
        Param::new(12, (if playing { 100u16 } else { 0 }).to_be_bytes()),
    ]);
    msg(
        NOW_PLAYING_UPDATE,
        vec![Param::new(0, item), Param::new(1, playback)],
    )
}

fn elapsed_ms(elapsed: Duration) -> u32 {
    u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX)
}

fn start_identification() -> Message {
    msg(START_IDENTIFICATION, vec![])
}

/// RequestAuthenticationCertificate with an empty parameter 0, which asks
/// for the serial first.
fn request_serial() -> Message {
    msg(
        REQUEST_AUTHENTICATION_CERTIFICATE,
        vec![Param::new(0, vec![])],
    )
}

fn parse_start_session(message: &Message) -> Result<WifiDetails, ExchangeError> {
    let wifi = param(message, 1).ok_or(ExchangeError::NoSsid(message.id))?;
    let wifi = decode_group(wifi).map_err(|e| ExchangeError::Malformed {
        id: message.id,
        reason: format!("Wi-Fi group: {e}"),
    })?;
    let ssid = string_param(&wifi, 0)
        .filter(|s| !s.is_empty())
        .ok_or(ExchangeError::NoSsid(message.id))?;
    Ok(WifiDetails {
        ssid,
        passphrase: string_param(&wifi, 1),
        channel: uint_param(&wifi, 2).and_then(|c| u8::try_from(c).ok()),
        ipv6: string_param(&wifi, 3).filter(|s| !s.is_empty()),
        port: uint_param(&message.params, 2).and_then(|p| u32::try_from(p).ok()),
        homekit_id: string_param(&message.params, 4).filter(|s| !s.is_empty()),
    })
}

fn parse_wifi_configuration(message: &Message) -> Result<WifiDetails, ExchangeError> {
    let ssid = string_param(&message.params, 1)
        .filter(|s| !s.is_empty())
        .ok_or(ExchangeError::NoSsid(message.id))?;
    Ok(WifiDetails {
        ssid,
        passphrase: string_param(&message.params, 2),
        channel: None,
        ipv6: None,
        port: None,
        homekit_id: None,
    })
}

/// StartLocationInformation byte for byte as the iPhone sends it (libs/iap2 "Known
/// parameters"): parameter 0 and the `800x` values as captured, empty parameters 1, 2 and 4
/// as the wanted list.
pub fn start_location_information() -> Message {
    msg(
        START_LOCATION_INFORMATION,
        vec![
            Param::new(0, 20u32.to_be_bytes()),
            Param::new(1, []),
            Param::new(0x8001, 250u32.to_be_bytes()),
            Param::new(2, []),
            Param::new(0x8002, 250u32.to_be_bytes()),
            Param::new(4, []),
            Param::new(0x8004, 20u32.to_be_bytes()),
        ],
    )
}

/// The NMEA sentences in a LocationInformation: every string parameter, split on line breaks,
/// keeping the pieces that start with `$`.
pub fn nmea_sentences(message: &Message) -> Vec<String> {
    message
        .params
        .iter()
        .filter_map(|p| decode_string(&p.data).ok())
        .flat_map(|text| {
            text.split(['\r', '\n'])
                .map(str::trim)
                .filter(|s| s.starts_with('$'))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> PhoneIdentity {
        PhoneIdentity::new("laptop", "02:11:22:33:44:55").unwrap()
    }

    fn ident_info(accepted: &[u16]) -> Message {
        let list: Vec<u8> = accepted.iter().flat_map(|id| id.to_be_bytes()).collect();
        msg(
            IDENTIFICATION_INFORMATION,
            vec![
                Param::new(0, iap2::encode_string("HU")),
                Param::new(7, list),
            ],
        )
    }

    #[test]
    fn rejects_placeholder_addresses() {
        assert!(PhoneIdentity::new("x", "00:00:00:00:00:00").is_err());
        assert!(PhoneIdentity::new("x", "02:11:22:33:44").is_err());
        assert!(PhoneIdentity::new("x", "02:11:22:33:44:5G").is_err());
        assert_eq!(identity().bluetooth_address, "02:11:22:33:44:55");
    }

    #[test]
    fn ignores_messages_out_of_order_and_unknown() {
        let mut ex = Exchange::new(identity(), Order::IdentificationFirst);
        ex.start();
        let r = ex.handle(&msg(AUTHENTICATION_RESPONSE, vec![])).unwrap();
        assert_eq!(r, Reaction::default());
        let r = ex.handle(&msg(0xea02, vec![])).unwrap();
        assert_eq!(r, Reaction::default());
    }

    #[test]
    fn missing_signature_parameter_stops() {
        let mut ex = Exchange::new(identity(), Order::IdentificationFirst);
        ex.start();
        ex.handle(&ident_info(&[])).unwrap();
        ex.handle(&msg(ACCESSORY_AUTHENTICATION_SERIAL_NUMBER, vec![]))
            .unwrap();
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        assert_eq!(
            ex.handle(&msg(AUTHENTICATION_RESPONSE, vec![])),
            Err(ExchangeError::EmptySignature)
        );
    }

    #[test]
    fn device_time_carries_negative_offsets() {
        let mut ex = Exchange::with_clock(identity(), Order::IdentificationFirst, || DeviceTime {
            unix_seconds: 1_800_000_000,
            utc_offset_minutes: -180,
            dst: false,
        });
        ex.start();
        ex.handle(&ident_info(&[])).unwrap();
        ex.handle(&msg(ACCESSORY_AUTHENTICATION_SERIAL_NUMBER, vec![]))
            .unwrap();
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        let r = ex
            .handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        assert_eq!(
            r.send.last().unwrap().id,
            REQUEST_ACCESSORY_WIFI_CONFIGURATION
        );
        let r = ex
            .handle(&msg(
                ACCESSORY_WIFI_CONFIGURATION,
                vec![Param::new(1, iap2::encode_string("Car"))],
            ))
            .unwrap();
        assert_eq!(r.send[0].params[1].data, vec![0xff, 0x4c]);
        assert_eq!(
            r.event,
            Some(ExchangeEvent::Wifi(WifiDetails {
                ssid: "Car".into(),
                passphrase: None,
                channel: None,
                ipv6: None,
                port: None,
                homekit_id: None,
            }))
        );
        assert!(ex.is_done());
    }
    #[test]
    fn auth_first_identifies_after_authentication_then_starts_carplay() {
        let mut ex = Exchange::new(identity(), Order::AuthFirst);
        let first = ex.start();
        assert_eq!(first, vec![request_serial()]);
        // Identification is not expected yet.
        assert_eq!(ex.handle(&ident_info(&[])).unwrap(), Reaction::default());
        ex.handle(&msg(ACCESSORY_AUTHENTICATION_SERIAL_NUMBER, vec![]))
            .unwrap();
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        let r = ex
            .handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        let ids: Vec<u16> = r.send.iter().map(|m| m.id).collect();
        assert_eq!(ids, [AUTHENTICATION_SUCCEEDED, START_IDENTIFICATION]);
        assert_eq!(r.event, Some(ExchangeEvent::Authenticated));
        let r = ex.handle(&ident_info(&[])).unwrap();
        let ids: Vec<u16> = r.send.iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            [
                IDENTIFICATION_ACCEPTED,
                REQUEST_ACCESSORY_WIFI_CONFIGURATION
            ]
        );
        assert!(matches!(r.event, Some(ExchangeEvent::Identified { .. })));
        assert_eq!(ex.order(), Order::AuthFirst);
    }

    #[test]
    fn time_and_language_go_first_when_the_head_unit_accepts_both() {
        let mut ex = Exchange::new(identity(), Order::AuthFirst);
        ex.early_updates_forced = true;
        ex.start();
        ex.handle(&msg(ACCESSORY_AUTHENTICATION_SERIAL_NUMBER, vec![]))
            .unwrap();
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        ex.handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        let accepted = [
            REQUEST_ACCESSORY_WIFI_CONFIGURATION,
            DEVICE_INFORMATION_UPDATE,
            DEVICE_LANGUAGE_UPDATE,
            DEVICE_TIME_UPDATE,
            WIRELESS_CARPLAY_UPDATE,
        ];
        let r = ex.handle(&ident_info(&accepted)).unwrap();
        let ids: Vec<u16> = r.send.iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            [
                IDENTIFICATION_ACCEPTED,
                DEVICE_INFORMATION_UPDATE,
                DEVICE_TIME_UPDATE,
                DEVICE_LANGUAGE_UPDATE,
                WIRELESS_CARPLAY_UPDATE,
                REQUEST_ACCESSORY_WIFI_CONFIGURATION
            ]
        );
        let r = ex
            .handle(&msg(
                ACCESSORY_WIFI_CONFIGURATION,
                vec![Param::new(1, iap2::encode_string("Car"))],
            ))
            .unwrap();
        assert!(r.send.is_empty());
    }

    fn identified_with(accepted: &[u16]) -> Vec<Message> {
        let mut ex = Exchange::new(
            PhoneIdentity::new("laptop", "AA:BB:CC:DD:EE:FF").unwrap(),
            Order::AuthFirst,
        );
        ex.early_updates_forced = true;
        ex.start();
        ex.handle(&msg(ACCESSORY_AUTHENTICATION_SERIAL_NUMBER, vec![]))
            .unwrap();
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        ex.handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        ex.handle(&ident_info(accepted)).unwrap().send
    }

    #[test]
    fn device_uuid_leads_the_early_updates_when_accepted() {
        let mut accepted = vec![
            REQUEST_ACCESSORY_WIFI_CONFIGURATION,
            DEVICE_LANGUAGE_UPDATE,
            DEVICE_TIME_UPDATE,
            DEVICE_UUID_UPDATE,
        ];
        let send = identified_with(&accepted);
        let ids: Vec<u16> = send.iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            [
                IDENTIFICATION_ACCEPTED,
                DEVICE_UUID_UPDATE,
                DEVICE_TIME_UPDATE,
                DEVICE_LANGUAGE_UPDATE,
                REQUEST_ACCESSORY_WIFI_CONFIGURATION
            ]
        );
        let bytes = iap2::encode_message(&send[1]).unwrap();
        // Parameter 0: the UUID text in UTF-8, ending in one 00 byte.
        assert_eq!(&bytes[10..], b"00000000-0000-4000-8000-AABBCCDDEEFF\0");
        assert_eq!(
            &bytes[..10],
            [0x40, 0x40, 0, 0x2f, 0x4e, 0x0c, 0, 0x29, 0, 0]
        );

        accepted.retain(|&id| id != DEVICE_UUID_UPDATE);
        let send = identified_with(&accepted);
        assert!(send.iter().all(|m| m.id != DEVICE_UUID_UPDATE));
    }

    #[test]
    fn transport_identifier_follows_the_early_updates_when_accepted() {
        let mut accepted = vec![
            REQUEST_ACCESSORY_WIFI_CONFIGURATION,
            DEVICE_LANGUAGE_UPDATE,
            DEVICE_TIME_UPDATE,
            WIRELESS_CARPLAY_UPDATE,
            DEVICE_TRANSPORT_IDENTIFIER,
        ];
        let send = identified_with(&accepted);
        let ids: Vec<u16> = send.iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            [
                IDENTIFICATION_ACCEPTED,
                DEVICE_TIME_UPDATE,
                DEVICE_LANGUAGE_UPDATE,
                WIRELESS_CARPLAY_UPDATE,
                DEVICE_TRANSPORT_IDENTIFIER,
                REQUEST_ACCESSORY_WIFI_CONFIGURATION
            ]
        );
        let bytes = iap2::encode_message(&send[4]).unwrap();
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        // Parameter 0: "AA:BB:CC:DD:EE:FF" in UTF-8, ending in one 00 byte.
        assert_eq!(
            hex,
            "4040001c4e0e00160000\
             41413a42423a43433a44443a45453a464600"
        );

        accepted.retain(|&id| id != DEVICE_TRANSPORT_IDENTIFIER);
        let send = identified_with(&accepted);
        assert!(send.iter().all(|m| m.id != DEVICE_TRANSPORT_IDENTIFIER));
    }

    #[test]
    fn tunnel_auth_first_stops_after_identification() {
        let mut ex =
            Exchange::with_options(identity(), ExchangeOptions::tunnel(Order::AuthFirst, true));
        // The plain certificate request: aa00 with no parameter.
        assert_eq!(
            ex.start(),
            vec![msg(REQUEST_AUTHENTICATION_CERTIFICATE, vec![])]
        );
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        let r = ex
            .handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        let ids: Vec<u16> = r.send.iter().map(|m| m.id).collect();
        assert_eq!(ids, [AUTHENTICATION_SUCCEEDED, START_IDENTIFICATION]);
        let r = ex.handle(&ident_info(&[CARPLAY_AVAILABILITY])).unwrap();
        let ids: Vec<u16> = r.send.iter().map(|m| m.id).collect();
        assert_eq!(ids, [IDENTIFICATION_ACCEPTED]);
        assert_eq!(r.event, Some(ExchangeEvent::TunnelReady));
        assert!(ex.is_done());
        assert_eq!(
            ex.handle(&msg(CARPLAY_START_SESSION, vec![])).unwrap(),
            Reaction::default()
        );
    }

    #[test]
    fn tunnel_identification_first_stops_after_authentication() {
        let mut ex = Exchange::with_options(
            identity(),
            ExchangeOptions::tunnel(Order::IdentificationFirst, true),
        );
        assert_eq!(ex.start(), vec![start_identification()]);
        let r = ex.handle(&ident_info(&[])).unwrap();
        let ids: Vec<u16> = r.send.iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            [IDENTIFICATION_ACCEPTED, REQUEST_AUTHENTICATION_CERTIFICATE]
        );
        assert!(r.send[1].params.is_empty());
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        let r = ex
            .handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        let ids: Vec<u16> = r.send.iter().map(|m| m.id).collect();
        assert_eq!(ids, [AUTHENTICATION_SUCCEEDED]);
        assert_eq!(r.event, Some(ExchangeEvent::TunnelReady));
        assert!(ex.is_done());
    }

    fn tunnel_done(answers: Answers) -> Exchange {
        let options = ExchangeOptions {
            answers,
            ..ExchangeOptions::tunnel(Order::IdentificationFirst, true)
        };
        let mut ex = Exchange::with_options(identity(), options);
        ex.start();
        ex.handle(&ident_info(&[])).unwrap();
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        ex.handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        assert!(ex.is_done());
        ex
    }

    fn hex(message: &Message) -> String {
        iap2::encode_message(message)
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The single answer to `id` sent with no parameters.
    fn answer(ex: &mut Exchange, id: u16) -> String {
        let r = ex.handle(&msg(id, vec![])).unwrap();
        assert_eq!(r.send.len(), 1, "{id:04x}");
        hex(&r.send[0])
    }

    #[test]
    fn answers_switch_values() {
        assert_eq!(Answers::parse(None), Ok(Answers::Off));
        assert_eq!(Answers::parse(Some("")), Ok(Answers::Off));
        assert_eq!(Answers::parse(Some("1")), Ok(Answers::Stopped));
        assert_eq!(Answers::parse(Some("stopped")), Ok(Answers::Stopped));
        assert_eq!(Answers::parse(Some("playing")), Ok(Answers::Playing));
        assert_eq!(Answers::parse(Some("yes")), Err("yes".to_owned()));
    }

    #[test]
    fn answers_call_state_with_no_call() {
        let mut ex = tunnel_done(Answers::Stopped);
        for _ in 0..2 {
            assert_eq!(
                answer(&mut ex, START_CALL_STATE_UPDATES),
                "4040000b41550005000200"
            );
        }
    }

    #[test]
    fn answers_communications_as_the_iphone() {
        let mut ex = tunnel_done(Answers::Stopped);
        assert_eq!(
            answer(&mut ex, START_COMMUNICATIONS_UPDATES),
            "404000614158 \
             0005000002 0005000105 0005000200 000b00044c6170746f7000 \
             0005000501 0005000601 0005000701 0005000801 \
             0005000900 0005000a00 0005000b00 0005000c01 \
             0005000d00 0005000e00 0005000f00 0005001000 0005001100"
                .replace(' ', "")
        );
    }

    #[test]
    fn answers_lists_with_two_updates() {
        let mut ex = tunnel_done(Answers::Stopped);
        let r = ex.handle(&msg(START_LIST_UPDATES, vec![])).unwrap();
        let sent: Vec<String> = r.send.iter().map(hex).collect();
        assert_eq!(
            sent,
            [
                "404000114171 0005000001 000600020000".replace(' ', ""),
                "404000114171 0005000501 000600070000".replace(' ', ""),
            ]
        );
    }

    #[test]
    fn answers_media_library_information_empty() {
        let mut ex = tunnel_done(Answers::Stopped);
        assert_eq!(
            answer(&mut ex, START_MEDIA_LIBRARY_INFORMATION),
            "404000064c01"
        );
    }

    #[test]
    fn leaves_media_library_updates_unhandled() {
        let mut ex = tunnel_done(Answers::Playing);
        let r = ex
            .handle(&msg(
                START_MEDIA_LIBRARY_UPDATES,
                vec![Param::new(0, iap2::encode_string("lib"))],
            ))
            .unwrap();
        assert_eq!(r, Reaction::default());
    }

    /// Group 0, the media item, as hex: persistent id 1, title "Laptop
    /// audio", duration 0, track 1 of 1, artist "carscreen".
    const ITEM: &str = "00430000 000c00000000000000000001 \
        001100014c6170746f7020617564696f00 0008000400000000 \
        000600070001 000600080001 000e000c63617273637265656e00";

    /// A full NowPlayingUpdate with the given status, elapsed ms and rate.
    fn full_now_playing(status: &str, elapsed: &str, rate: &str) -> String {
        format!(
            "404000855001 {ITEM} 003c0001 00050000{status} 00080001{elapsed} \
             0008000200000000 0008000300000001 0005000500 0005000600 \
             000b00074c6170746f7000 0006000c{rate}"
        )
        .replace(' ', "")
    }

    #[test]
    fn stopped_now_playing_answers_each_subscription_once() {
        let mut ex = tunnel_done(Answers::Stopped);
        for _ in 0..2 {
            assert_eq!(
                answer(&mut ex, START_NOW_PLAYING_UPDATES),
                full_now_playing("00", "00000000", "0000")
            );
        }
        assert_eq!(ex.next_repeat(), None);
        assert!(ex.tick(Instant::now() + Duration::from_secs(5)).is_empty());
    }

    #[test]
    fn playing_now_playing_repeats_elapsed_time_until_stopped() {
        let mut ex = tunnel_done(Answers::Playing);
        let t0 = Instant::now();
        let r = ex
            .handle_at(&msg(START_NOW_PLAYING_UPDATES, vec![]), t0)
            .unwrap();
        assert_eq!(hex(&r.send[0]), full_now_playing("01", "00000000", "0064"));
        assert_eq!(ex.next_repeat(), Some(t0 + Duration::from_secs(1)));
        assert!(ex.tick(t0 + Duration::from_millis(500)).is_empty());

        let repeat = ex.tick(t0 + Duration::from_secs(1));
        assert_eq!(
            hex(&repeat[0]),
            "404000125001 000c0001 00080001000003e8".replace(' ', "")
        );
        assert_eq!(ex.next_repeat(), Some(t0 + Duration::from_secs(2)));
        let repeat = ex.tick(t0 + Duration::from_millis(2010));
        assert_eq!(
            hex(&repeat[0]),
            "404000125001 000c0001 00080001000007da".replace(' ', "")
        );
        assert_eq!(ex.next_repeat(), Some(t0 + Duration::from_secs(3)));

        // Other Stop messages leave the now playing repeats alone.
        for stop in [
            STOP_CALL_STATE_UPDATES,
            STOP_COMMUNICATIONS_UPDATES,
            STOP_LIST_UPDATES,
        ] {
            assert_eq!(ex.handle(&msg(stop, vec![])).unwrap(), Reaction::default());
        }
        assert!(ex.next_repeat().is_some());

        let r = ex.handle(&msg(STOP_NOW_PLAYING_UPDATES, vec![])).unwrap();
        assert_eq!(r, Reaction::default());
        assert_eq!(ex.next_repeat(), None);
        assert!(ex.tick(t0 + Duration::from_secs(10)).is_empty());
    }

    #[test]
    fn a_repeated_subscription_keeps_the_elapsed_count() {
        let mut ex = tunnel_done(Answers::Playing);
        let t0 = Instant::now();
        ex.handle_at(&msg(START_NOW_PLAYING_UPDATES, vec![]), t0)
            .unwrap();
        ex.tick(t0 + Duration::from_secs(1));
        let r = ex
            .handle_at(
                &msg(START_NOW_PLAYING_UPDATES, vec![]),
                t0 + Duration::from_millis(1500),
            )
            .unwrap();
        // 1500 ms, still counted from the first answer.
        assert_eq!(hex(&r.send[0]), full_now_playing("01", "000005dc", "0064"));
        assert_eq!(ex.next_repeat(), Some(t0 + Duration::from_secs(2)));
        let repeat = ex.tick(t0 + Duration::from_secs(2));
        assert_eq!(
            hex(&repeat[0]),
            "404000125001 000c0001 00080001000007d0".replace(' ', "")
        );

        // After a Stop, a new subscription still counts from the first one.
        ex.handle(&msg(STOP_NOW_PLAYING_UPDATES, vec![])).unwrap();
        let r = ex
            .handle_at(
                &msg(START_NOW_PLAYING_UPDATES, vec![]),
                t0 + Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(hex(&r.send[0]), full_now_playing("01", "00001388", "0064"));
        assert_eq!(ex.next_repeat(), Some(t0 + Duration::from_secs(6)));
    }

    const ALL_DEVICE_UPDATES: [u16; 5] = [
        DEVICE_UUID_UPDATE,
        DEVICE_INFORMATION_UPDATE,
        DEVICE_LANGUAGE_UPDATE,
        WIRELESS_CARPLAY_UPDATE,
        DEVICE_TRANSPORT_IDENTIFIER,
    ];

    /// What the phone sends when a tunnel exchange in `order` finishes,
    /// with the head unit accepting `accepted`.
    fn tunnel_finish(order: Order, answers: Answers, accepted: &[u16]) -> Vec<Message> {
        let options = ExchangeOptions {
            answers,
            ..ExchangeOptions::tunnel(order, true)
        };
        let mut ex = Exchange::with_options(identity(), options);
        ex.device_identifier = "0123456789ABCDEF01234567".into();
        ex.start();
        if order == Order::IdentificationFirst {
            ex.handle(&ident_info(accepted)).unwrap();
        }
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        let mut last = ex
            .handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        if order == Order::AuthFirst {
            last = ex.handle(&ident_info(accepted)).unwrap();
        }
        assert!(ex.is_done());
        assert_eq!(last.event, Some(ExchangeEvent::TunnelReady));
        last.send
    }

    #[test]
    fn sends_device_updates_when_the_tunnel_exchange_is_done() {
        for (order, first) in [
            (Order::AuthFirst, IDENTIFICATION_ACCEPTED),
            (Order::IdentificationFirst, AUTHENTICATION_SUCCEEDED),
        ] {
            let send = tunnel_finish(order, Answers::Stopped, &ALL_DEVICE_UPDATES);
            let ids: Vec<u16> = send.iter().map(|m| m.id).collect();
            assert_eq!(
                ids,
                [
                    first,
                    DEVICE_UUID_UPDATE,
                    DEVICE_INFORMATION_UPDATE,
                    DEVICE_LANGUAGE_UPDATE,
                    WIRELESS_CARPLAY_UPDATE,
                    DEVICE_TRANSPORT_IDENTIFIER
                ]
            );
            assert_eq!(
                hex(&send[1]),
                format!(
                    "4040002f4e0c00290000{}",
                    b"00000000-0000-4000-8000-021122334455\0"
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                )
            );
            assert_eq!(hex(&send[2]), "404000114e09000b00006c6170746f7000");
            assert_eq!(
                hex(&send[3]),
                "4040000d4e0a0007000065 6e00".replace(' ', "")
            );
            assert_eq!(hex(&send[4]), "4040000b4e0d00050000 01".replace(' ', ""));
            // 57 bytes: the lower-case address, then the device identifier.
            assert_eq!(
                hex(&send[5]),
                format!(
                    "404000394e0e 00160000{} 001d0001{}",
                    b"02:11:22:33:44:55\0"
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>(),
                    b"0123456789ABCDEF01234567\0"
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                )
                .replace(' ', "")
            );
        }
    }

    #[test]
    fn device_updates_follow_the_accepted_list() {
        let send = tunnel_finish(
            Order::AuthFirst,
            Answers::Playing,
            &[DEVICE_LANGUAGE_UPDATE, DEVICE_TRANSPORT_IDENTIFIER],
        );
        let ids: Vec<u16> = send.iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            [
                IDENTIFICATION_ACCEPTED,
                DEVICE_LANGUAGE_UPDATE,
                DEVICE_TRANSPORT_IDENTIFIER
            ]
        );
        let send = tunnel_finish(Order::AuthFirst, Answers::Stopped, &[]);
        let ids: Vec<u16> = send.iter().map(|m| m.id).collect();
        assert_eq!(ids, [IDENTIFICATION_ACCEPTED]);
    }

    #[test]
    fn no_device_updates_with_the_switch_off() {
        for order in [Order::AuthFirst, Order::IdentificationFirst] {
            let send = tunnel_finish(order, Answers::Off, &ALL_DEVICE_UPDATES);
            assert_eq!(send.len(), 1, "{send:?}");
        }
    }

    #[test]
    fn device_identifier_hashes_the_trimmed_machine_id() {
        // SHA-256("abc") starts ba7816bf8f01cfea414140de.
        assert_eq!(
            device_identifier_from(Some(b"abc\n"), "AA:BB:CC:DD:EE:FF"),
            "BA7816BF8F01CFEA414140DE"
        );
        // SHA-256("AA:BB:CC:DD:EE:FF") starts 261900fb1113aa4db748173e.
        assert_eq!(
            device_identifier_from(None, "AA:BB:CC:DD:EE:FF"),
            "261900FB1113AA4DB748173E"
        );
    }

    #[test]
    fn device_identifier_is_stable_and_shaped_like_the_iphones() {
        let id = device_identifier("02:11:22:33:44:55");
        assert_eq!(id.len(), 24);
        assert!(
            id.chars()
                .all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c)),
            "{id}"
        );
        assert_eq!(id, device_identifier("02:11:22:33:44:55"));
    }

    #[test]
    fn leaves_hid_unanswered() {
        let mut ex = tunnel_done(Answers::Playing);
        let r = ex
            .handle(&msg(0x6800, vec![Param::new(0, [0, 1])]))
            .unwrap();
        assert_eq!(r, Reaction::default());
    }

    #[test]
    fn answers_nothing_when_off_or_before_the_exchange_is_done() {
        let mut ex = tunnel_done(Answers::Off);
        for id in [
            START_CALL_STATE_UPDATES,
            START_NOW_PLAYING_UPDATES,
            START_MEDIA_LIBRARY_INFORMATION,
        ] {
            assert_eq!(ex.handle(&msg(id, vec![])).unwrap(), Reaction::default());
        }
        assert_eq!(ex.next_repeat(), None);

        let options = ExchangeOptions {
            answers: Answers::Playing,
            ..ExchangeOptions::tunnel(Order::IdentificationFirst, true)
        };
        let mut ex = Exchange::with_options(identity(), options);
        ex.start();
        assert_eq!(
            ex.handle(&msg(START_CALL_STATE_UPDATES, vec![])).unwrap(),
            Reaction::default()
        );
    }

    #[test]
    fn bluetooth_mode_never_answers_subscriptions() {
        let options = ExchangeOptions {
            answers: Answers::Playing,
            ..ExchangeOptions::bluetooth(Order::IdentificationFirst)
        };
        assert_eq!(
            ExchangeOptions::bluetooth(Order::AuthFirst).answers,
            Answers::Off
        );
        let mut ex = Exchange::with_options(identity(), options);
        ex.start();
        ex.handle(&ident_info(&[])).unwrap();
        ex.handle(&msg(ACCESSORY_AUTHENTICATION_SERIAL_NUMBER, vec![]))
            .unwrap();
        ex.handle(&msg(
            AUTHENTICATION_CERTIFICATE,
            vec![Param::new(0, vec![1])],
        ))
        .unwrap();
        ex.handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        ex.handle(&msg(
            ACCESSORY_WIFI_CONFIGURATION,
            vec![Param::new(1, iap2::encode_string("Car"))],
        ))
        .unwrap();
        assert!(ex.is_done());
        for id in [
            START_CALL_STATE_UPDATES,
            START_COMMUNICATIONS_UPDATES,
            START_LIST_UPDATES,
            START_NOW_PLAYING_UPDATES,
            START_MEDIA_LIBRARY_INFORMATION,
            START_MEDIA_LIBRARY_UPDATES,
        ] {
            assert_eq!(ex.handle(&msg(id, vec![])).unwrap(), Reaction::default());
        }
        assert_eq!(ex.next_repeat(), None);
    }

    fn location_tunnel(accepted: &[u16]) -> (Exchange, Reaction) {
        let options = ExchangeOptions {
            answers: Answers::Off,
            location: true,
            ..ExchangeOptions::tunnel(Order::IdentificationFirst, true)
        };
        let mut ex = Exchange::with_options(identity(), options);
        ex.start();
        ex.handle(&ident_info(accepted)).unwrap();
        ex.handle(&msg(AUTHENTICATION_CERTIFICATE, vec![Param::new(0, vec![1])]))
            .unwrap();
        let done = ex
            .handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        assert!(ex.is_done());
        (ex, done)
    }

    #[test]
    fn location_request_is_the_iphones() {
        // The iPhone's StartLocationInformation, 50 bytes (captured 2026-11-24).
        assert_eq!(
            hex(&start_location_information()),
            [
                "40400032fffa",
                "0008000000000014",
                "00040001",
                "00088001000000fa",
                "00040002",
                "00088002000000fa",
                "00040004",
                "0008800400000014",
            ]
            .concat()
        );
    }

    #[test]
    fn asks_for_location_only_when_on_and_accepted() {
        let (_, done) = location_tunnel(&[START_LOCATION_INFORMATION]);
        assert_eq!(done.send.last(), Some(&start_location_information()));
        assert_eq!(done.event, Some(ExchangeEvent::TunnelReady));

        let (_, done) = location_tunnel(&[]);
        assert!(!done.send.iter().any(|m| m.id == START_LOCATION_INFORMATION));

        let options = ExchangeOptions {
            location: false,
            ..ExchangeOptions::tunnel(Order::IdentificationFirst, true)
        };
        let mut ex = Exchange::with_options(identity(), options);
        ex.start();
        ex.handle(&ident_info(&[START_LOCATION_INFORMATION])).unwrap();
        ex.handle(&msg(AUTHENTICATION_CERTIFICATE, vec![Param::new(0, vec![1])]))
            .unwrap();
        let done = ex
            .handle(&msg(AUTHENTICATION_RESPONSE, vec![Param::new(0, vec![1])]))
            .unwrap();
        assert!(!done.send.iter().any(|m| m.id == START_LOCATION_INFORMATION));
        let fix = msg(LOCATION_INFORMATION, vec![Param::new(0, iap2::encode_string("$GPRMC,1*00"))]);
        assert_eq!(ex.handle(&fix).unwrap().event, None);
    }

    #[test]
    fn location_information_in_either_shape() {
        let (mut ex, _) = location_tunnel(&[START_LOCATION_INFORMATION]);
        let gga = "$GPGGA,123519.00,3436.2220,S,05822.8960,W,1,09,0.9,25.0,M,15.0,M,,*57";
        let rmc = "$GPRMC,123519.00,A,3436.2220,S,05822.8960,W,27.0,084.4,291126,,,A*64";
        // One sentence per message, as the Peugeot sends them.
        let one = msg(LOCATION_INFORMATION, vec![Param::new(0, iap2::encode_string(gga))]);
        assert_eq!(
            ex.handle(&one).unwrap(),
            Reaction {
                send: vec![],
                event: Some(ExchangeEvent::Location(vec![gga.into()])),
            }
        );
        // Several per message, as the Toyota sends them, and line endings inside one.
        let many = msg(
            LOCATION_INFORMATION,
            vec![
                Param::new(0, iap2::encode_string(&format!("{gga}\r\n"))),
                Param::new(0, iap2::encode_string(&format!("{rmc}\r\n$PASCD,1*00"))),
            ],
        );
        assert_eq!(
            ex.handle(&many).unwrap().event,
            Some(ExchangeEvent::Location(vec![gga.into(), rmc.into(), "$PASCD,1*00".into()]))
        );
        let empty = msg(LOCATION_INFORMATION, vec![Param::new(0, iap2::encode_string(""))]);
        assert_eq!(ex.handle(&empty).unwrap(), Reaction::default());
    }
}
