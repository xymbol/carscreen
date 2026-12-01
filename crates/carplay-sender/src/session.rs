//! One CarPlay screen session, from the control connection to streaming
//! video and receiving touches.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airplay::{Channel, Side, channel_keys};
use anyhow::{Context, Result, anyhow};
use carplay_bluetooth::{Order, PhoneIdentity};
use plist::{Dictionary, Value};
use rand::Rng;
use tokio::net::{TcpStream, UdpSocket};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{debug, info, trace, warn};

use crate::modes::{self, ACCESSORY, CONTROLLER, MAIN_AUDIO, MAIN_SCREEN, Modes, NOBODY};
use crate::pairing::{Store, pair};
use crate::plists::{self, dict, get_array, get_int, get_str, int};
use crate::rtsp::{self, Connection, PLIST};
use crate::touch::{HidDevice, Sink, Tracker, Uinput};
use crate::tunnel::{self, TunnelOut};
use crate::video::ScreenControl;
use crate::{app_events, audio, timing, video};

pub const SOURCE_VERSION: &str = "566.25.21";
const KEEP_ALIVE_EVERY: Duration = Duration::from_secs(10);
const FEEDBACK_EVERY: Duration = Duration::from_secs(1);
const SCREEN_STREAM: i64 = 110;
const LATENCY_MS: i64 = 75;
/// Send `disableBluetooth` this long after RECORD even without a finished tunnel exchange.
const DISABLE_BLUETOOTH_AFTER: Duration = Duration::from_secs(15);
/// How long a suspend waits for the video task to close the screen connection.
const SCREEN_CLOSE_WAIT: Duration = Duration::from_secs(1);

pub struct Options {
    pub receiver: String,
    pub video_cmd: String,
    pub uinput: bool,
    /// Take the main screen after RECORD (libs/session "The phone's own requests").
    pub take_screen: bool,
    /// A command printing PCM S16LE 48 kHz stereo; `None` means no audio stream.
    pub audio_cmd: Option<String>,
    /// Run the iAP2 tunnel and send `disableBluetooth`.
    pub tunnel: bool,
    /// Message order over the tunnel.
    pub tunnel_order: Order,
    /// Flags of video config frames.
    pub config_flags: u16,
    pub state_dir: PathBuf,
    /// `deviceID` for initial setup; head units expect the phone's Bluetooth address.
    pub device_id: Option<String>,
    /// `macAddress` for initial setup; the phone's Wi-Fi MAC.
    pub mac_address: Option<String>,
    /// Where to append per-second video stats (JSON lines); `None` records nothing.
    pub stats_file: Option<PathBuf>,
    /// The Unix socket serving events to apps (libs/events); `None` serves none.
    pub events_socket: Option<PathBuf>,
}

/// The display to stream to, from `/info`.
#[derive(Debug, Clone)]
pub struct Display {
    pub uuid: String,
    pub width: u32,
    pub height: u32,
}

fn parse_info(info: &Dictionary) -> Result<(Display, Vec<HidDevice>)> {
    let displays: Vec<(Display, &Dictionary)> = get_array(info, "displays")
        .iter()
        .filter_map(Value::as_dictionary)
        .map(|d| -> Result<_> {
            let display = Display {
                uuid: get_str(d, "uuid").unwrap_or_default().to_owned(),
                width: get_int(d, "widthPixels").context("display has no widthPixels")? as u32,
                height: get_int(d, "heightPixels").context("display has no heightPixels")? as u32,
            };
            Ok((display, d))
        })
        .collect::<Result<_>>()?;
    let (main, raw) = displays
        .first()
        .ok_or_else(|| anyhow!("/info lists no displays"))?;
    info!(
        uuid = %main.uuid,
        width = main.width,
        height = main.height,
        physical_mm = ?(get_int(raw, "widthPhysical"), get_int(raw, "heightPhysical")),
        max_fps = ?get_int(raw, "maxFPS"),
        "/info: streaming to display 0"
    );
    let mut devices = Vec::new();
    for d in get_array(info, "hidDevices")
        .iter()
        .filter_map(Value::as_dictionary)
    {
        let display_uuid = get_str(d, "displayUUID");
        let target = displays
            .iter()
            .map(|(display, _)| display)
            .find(|x| Some(x.uuid.as_str()) == display_uuid)
            .unwrap_or(main);
        let device = HidDevice {
            uuid: get_str(d, "uuid").unwrap_or_default().to_owned(),
            name: get_str(d, "name").unwrap_or_default().to_owned(),
            descriptor: d
                .get("hidDescriptor")
                .and_then(Value::as_data)
                .unwrap_or_default()
                .to_vec(),
            width: target.width,
            height: target.height,
        };
        info!(
            uuid = %device.uuid,
            name = %device.name,
            descriptor_len = device.descriptor.len(),
            vendor = ?get_int(d, "hidVendorID"),
            product = ?get_int(d, "hidProductID"),
            "/info: HID device"
        );
        devices.push(device);
    }
    Ok((main.clone(), devices))
}

fn mac_style_id(ltpk: &[u8; 32]) -> String {
    let mut bytes = [0u8; 6];
    bytes[1..].copy_from_slice(&ltpk[..5]);
    bytes[0] = 0x02;
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Connects, retrying refused connections for up to 3 s: a head unit may open a port a moment
/// after naming it (2026-11-22, Peugeot refused its event port right after setup).
async fn connect_retry(addr: SocketAddr, what: &str) -> std::io::Result<TcpStream> {
    let mut last = None;
    for attempt in 0..30 {
        match TcpStream::connect(addr).await {
            Ok(stream) => {
                if attempt > 0 {
                    info!(%addr, attempt, "{what}: connected after retrying");
                }
                return Ok(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                last = Some(e);
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("at least one attempt"))
}

fn uuid_upper() -> String {
    uuid::Uuid::new_v4().to_string().to_uppercase()
}

/// `SETUP /` for the screen stream (libs/session "Screen stream").
fn screen_setup_request(stream_id: i64, display_uuid: &str) -> Value {
    dict([(
        "streams",
        Value::Array(vec![dict([
            ("type", int(SCREEN_STREAM)),
            ("streamConnectionID", int(stream_id)),
            ("latencyMs", int(LATENCY_MS)),
            ("uuid", Value::String(display_uuid.to_owned())),
        ])]),
    )])
}

/// The screen stream's `dataPort` from a `SETUP /` response.
fn screen_data_port(response: &Dictionary) -> Result<i64> {
    get_array(response, "streams")
        .iter()
        .filter_map(Value::as_dictionary)
        .find(|s| get_int(s, "type") == Some(SCREEN_STREAM))
        .and_then(|s| get_int(s, "dataPort"))
        .context("screen SETUP response has no dataPort")
}

/// `TEARDOWN /` for the screen stream alone.
fn screen_teardown_request() -> Value {
    dict([(
        "streams",
        Value::Array(vec![dict([("type", int(SCREEN_STREAM))])]),
    )])
}

/// A random `streamConnectionID` in 1 to 2^63 - 1 that differs from `previous`.
fn new_stream_id(previous: i64) -> i64 {
    loop {
        let id: i64 = rand::thread_rng().gen_range(1..=i64::MAX);
        if id != previous {
            return id;
        }
    }
}

/// Whether the state after an accepted `changeModes` from the head unit suspends the screen
/// stream: the switch is on, the stream runs, and the head unit took the screen. A borrow
/// (reversing camera, display off) keeps the stream running.
fn suspends_screen(switch_on: bool, suspended: bool, modes: &Modes) -> bool {
    switch_on && !suspended && modes.screen.user == ACCESSORY && modes.screen.owner == ACCESSORY
}

/// Whether the state after an accepted `changeModes` from the head unit resumes a suspended
/// screen stream: the head unit gave the screen back (the end of a borrow, for example).
fn resumes_screen(switch_on: bool, suspended: bool, modes: &Modes) -> bool {
    switch_on && suspended && modes.phone_has(MAIN_SCREEN)
}

/// Whether the head unit is borrowing the main screen from the phone (reversing camera,
/// display off).
fn screen_borrowed(modes: &Modes) -> bool {
    modes.screen.user == ACCESSORY && modes.screen.owner == CONTROLLER
}

async fn plist_request(
    control: &mut Connection,
    method: &str,
    path: &str,
    body: &Value,
) -> Result<Dictionary> {
    let response = control
        .request(method, path, &[], Some(PLIST), &plists::encode(body)?)
        .await?;
    if response.body.is_empty() {
        return Ok(Dictionary::new());
    }
    plists::decode_dict(&response.body)
}

/// What the events channel hands to the session loop, which owns the
/// control channel.
#[derive(Debug)]
enum SessionEvent {
    /// The head unit's `changeModes` was accepted.
    ModesChanged,
    RequestUi,
    /// The head unit sent `disableBluetooth` itself.
    HeadUnitDisabledBluetooth,
}

/// What the events channel needs to act on commands.
struct EventsContext {
    modes: Arc<Mutex<Modes>>,
    devices: Vec<HidDevice>,
    tracker: Tracker,
    sink: Sink,
    force_key_frame: Arc<AtomicBool>,
    session: mpsc::UnboundedSender<SessionEvent>,
    /// Where the head unit's tunnel bytes go; `None` with the tunnel off.
    tunnel_in: Option<mpsc::UnboundedSender<Vec<u8>>>,
}

impl EventsContext {
    fn command(&mut self, command: &Dictionary) -> Result<Option<Value>> {
        let kind = get_str(command, "type").unwrap_or_default();
        // The test head unit sends hidSendReport's fields next to `type`
        // rather than under `params`; accept both.
        let params = command
            .get("params")
            .and_then(Value::as_dictionary)
            .unwrap_or(command);
        match kind {
            "changeModes" => {
                let mut modes = self.modes.lock().expect("modes lock");
                let before = modes.summary();
                let answer = modes.change_modes(params);
                let status = answer
                    .as_dictionary()
                    .and_then(|d| get_int(d, "status"))
                    .unwrap_or(-1);
                if status == 0 {
                    info!(request = ?params, "modes: changeModes accepted: {before} -> {}", modes.summary());
                    let _ = self.session.send(SessionEvent::ModesChanged);
                } else {
                    info!(request = ?params, "modes: changeModes refused (status 1), still {before}");
                }
                Ok(Some(answer))
            }
            "requestUI" => {
                info!(params = ?params, "events: requestUI");
                let _ = self.session.send(SessionEvent::RequestUi);
                Ok(None)
            }
            "iAPSendMessage" => {
                let data = params
                    .get("data")
                    .and_then(Value::as_data)
                    .unwrap_or_default();
                match &self.tunnel_in {
                    Some(tunnel) => {
                        let _ = tunnel.send(data.to_vec());
                    }
                    None => info!(bytes = data.len(), "events: iAPSendMessage, tunnel off"),
                }
                Ok(None)
            }
            "disableBluetooth" => {
                info!(params = ?params, "events: disableBluetooth from the head unit");
                let _ = self.session.send(SessionEvent::HeadUnitDisabledBluetooth);
                Ok(None)
            }
            "hidSendReport" => {
                let uuid = get_str(params, "uuid").unwrap_or_default();
                let report = params
                    .get("hidReport")
                    .and_then(Value::as_data)
                    .unwrap_or_default();
                debug!(uuid, report = %hex::encode(report), "events: hidSendReport");
                match self.devices.iter().find(|d| d.uuid == uuid) {
                    Some(device) => match self.tracker.report(device, report) {
                        Ok(events) => {
                            for event in events {
                                self.sink.deliver(device, event);
                            }
                        }
                        Err(e) => warn!("events: undecodable HID report from {uuid}: {e}"),
                    },
                    None => warn!("events: HID report from unknown device {uuid:?}"),
                }
                Ok(None)
            }
            "forceKeyFrame" => {
                info!("events: forceKeyFrame");
                self.force_key_frame.store(true, Ordering::Relaxed);
                Ok(None)
            }
            "setNightMode" => {
                // The parameter's name is not captured yet: take the first boolean
                // (libs/events "night_mode").
                info!(params = ?params, "events: setNightMode");
                match params.values().find_map(Value::as_boolean) {
                    Some(on) => app_events::night_mode(on),
                    None => warn!("events: setNightMode without a boolean"),
                }
                Ok(None)
            }
            other => {
                info!(params = ?params, "events: {other}, no action");
                Ok(None)
            }
        }
    }
}

async fn events_loop(mut conn: Connection, mut ctx: EventsContext) -> Result<()> {
    loop {
        let request = conn.read_message().await?;
        let Some((method, path)) = request.request_line() else {
            warn!(start = %request.start, "events: not a request, ignored");
            continue;
        };
        let answer = if (method, path) == ("POST", "/command") && !request.body.is_empty() {
            match plists::decode_dict(&request.body) {
                Ok(command) => ctx.command(&command)?,
                Err(e) => {
                    warn!("events: bad command body: {e:#}");
                    None
                }
            }
        } else {
            info!(method, path, "events: request, answered 200");
            None
        };
        match answer {
            Some(body) => {
                conn.respond(&request, Some(PLIST), &plists::encode(&body)?)
                    .await?
            }
            None => conn.respond(&request, None, &[]).await?,
        }
    }
}

async fn keep_alive(socket: UdpSocket, to: SocketAddr) -> Result<()> {
    let mut ticker = tokio::time::interval(KEEP_ALIVE_EVERY);
    loop {
        ticker.tick().await;
        socket.send_to(&[0u8; 4], to).await?;
        debug!(%to, "keep-alive sent");
    }
}

async fn finished(handle: &mut JoinHandle<Result<()>>) -> Result<()> {
    match handle.await {
        Ok(result) => result,
        Err(e) => Err(anyhow!("task failed: {e}")),
    }
}

/// Runs the session until the receiver goes away, the video command ends or
/// the process is told to stop.
/// Runs one session, serving the events socket around it when asked to.
pub async fn run(options: Options) -> Result<()> {
    if let Some(path) = &options.events_socket {
        app_events::start(path).await;
    }
    let outcome = run_session(options).await;
    app_events::stop().await;
    outcome
}

async fn run_session(options: Options) -> Result<()> {
    let address = options.receiver.clone();
    let receiver: SocketAddr = tokio::net::lookup_host(&address)
        .await
        .with_context(|| format!("resolving {address}"))?
        .next()
        .ok_or_else(|| anyhow!("{address} resolves to nothing"))?;
    let mut store = Store::open(&options.state_dir)?;
    info!(
        state_dir = %options.state_dir.display(),
        pairing_id = %store.identity.pairing_id,
        "sender identity loaded"
    );

    // 1. Control connection.
    let stream = TcpStream::connect(receiver)
        .await
        .with_context(|| format!("connecting to {receiver}"))?;
    stream.set_nodelay(true)?;
    // Keep the IPv6 scope (interface) on every address: link-local needs it.
    let mut local_any = stream.local_addr()?;
    local_any.set_port(0);
    let at_port = |port: u16| {
        let mut a = receiver;
        a.set_port(port);
        a
    };
    info!(%receiver, "step 1: control channel connected");
    let mut control = Connection::new("control", stream);

    // The identity SETUP sends, chosen now for the device headers below.
    let derived_id = mac_style_id(&store.identity.ltpk());
    let device_id = options
        .device_id
        .clone()
        .unwrap_or_else(|| derived_id.clone());
    let mac_address = options.mac_address.clone().unwrap_or(derived_id);
    // Field-test switch (2026-11-22): with CARPLAY_IPHONE_IDENTITY set, describe the sender the
    // way a phone does; the Peugeot accepted setup then dropped the session with our own names.
    let iphone_identity = std::env::var_os("CARPLAY_IPHONE_IDENTITY").is_some();
    let client_name = if iphone_identity {
        "iPhone"
    } else {
        "carscreen"
    };
    // Field switch: CARPLAY_DEVICE_HEADERS=1 adds X-Apple-Device-ID and X-Apple-Client-Name to
    // every control request, pairing included.
    let device_headers = rtsp::device_headers(
        std::env::var_os("CARPLAY_DEVICE_HEADERS").is_some_and(|v| v == "1"),
        &device_id,
        client_name,
    )?;
    if let [(_, id), (_, name)] = device_headers.as_slice() {
        info!(device_id = %id, client_name = %name, "device headers on");
    }
    control.set_headers(device_headers);

    // 2-4. Pairing, then encryption.
    let shared = pair(&mut control, &mut store, &address).await?;
    control.encrypt(channel_keys(&shared, Channel::Control, Side::Client)?);
    info!("step 4: control channel encrypted");

    // 5. Timing.
    let timing_socket = UdpSocket::bind(local_any).await?;
    let timing_port = timing_socket.local_addr()?.port();
    let mut timing_task = tokio::spawn(timing::serve(timing_socket));
    info!(timing_port, "step 5: timing server listening");

    // 6. Initial setup.
    info!(%device_id, %mac_address, "initial setup identity");
    let mut setup = dict([
        ("deviceID", Value::String(device_id.clone())),
        ("macAddress", Value::String(mac_address)),
        ("model", Value::String("carscreen".into())),
        ("name", Value::String(client_name.into())),
        (
            "osBuildVersion",
            Value::String(env!("CARGO_PKG_VERSION").into()),
        ),
        ("sessionUUID", Value::String(uuid_upper())),
        ("sessionCorrelationUUID", Value::String(uuid_upper())),
        ("sourceVersion", Value::String(SOURCE_VERSION.into())),
        ("timingPort", int(i64::from(timing_port))),
        ("statsCollectionEnabled", Value::Boolean(false)),
        ("keepAliveLowPower", Value::Boolean(true)),
        ("updateSessionRequest", Value::Boolean(false)),
    ]);
    if iphone_identity && let Value::Dictionary(d) = &mut setup {
        d.insert("model".into(), Value::String("iPhone17,1".into()));
        d.insert("osName".into(), Value::String("iPhone OS".into()));
        d.insert("osVersion".into(), Value::String("26.1".into()));
        d.insert("osBuildVersion".into(), Value::String("23B85".into()));
    }
    let response = plist_request(&mut control, "SETUP", "/setup", &setup).await?;
    info!(response = ?response, "initial setup response");
    let event_port = get_int(&response, "eventPort").context("SETUP response has no eventPort")?;
    let keep_alive_port = get_int(&response, "keepAlivePort");
    info!(
        event_port,
        keep_alive_port = ?keep_alive_port,
        receiver_timing_port = ?get_int(&response, "timingPort"),
        "step 6: initial setup done"
    );

    // Field-test switches (2026-11-22, Peugeot closed the control channel on GET /info):
    // CARPLAY_EVENTS_BEFORE_INFO connects the events channel before /info, and
    // CARPLAY_INFO_NO_BODY sends GET /info without a body.
    let early_events = if std::env::var_os("CARPLAY_EVENTS_BEFORE_INFO").is_some() {
        let stream = connect_retry(at_port(event_port as u16), "events")
            .await
            .context("connecting the events channel")?;
        stream.set_nodelay(true)?;
        let mut events = Connection::new("events", stream);
        events.encrypt(channel_keys(&shared, Channel::Events, Side::Server)?);
        info!(event_port, "events channel connected before /info");
        Some(events)
    } else {
        None
    };

    // 7. /info.
    let info = if std::env::var_os("CARPLAY_INFO_NO_BODY").is_some() {
        let response = control.request("GET", "/info", &[], None, &[]).await?;
        if response.body.is_empty() {
            Dictionary::new()
        } else {
            plists::decode_dict(&response.body)?
        }
    } else {
        plist_request(
            &mut control,
            "GET",
            "/info",
            &Value::Dictionary(Dictionary::new()),
        )
        .await?
    };
    info!(
        name = ?get_str(&info, "name"),
        model = ?get_str(&info, "model"),
        source_version = ?get_str(&info, "sourceVersion"),
        "step 7: /info received"
    );
    info!(info = ?info, "/info response");
    let (display, devices) = parse_info(&info)?;
    let car_events = car_for_events(&info, &display);
    let initial_modes = info.get("modes").and_then(Value::as_dictionary);
    let modes = Arc::new(Mutex::new(Modes::from_info(initial_modes)));
    info!(
        modes = ?initial_modes,
        "modes: initial state {}",
        modes.lock().expect("modes lock").summary()
    );

    // 8. Events channel.
    let events = match early_events {
        Some(events) => events,
        None => {
            let events_stream = connect_retry(at_port(event_port as u16), "events")
                .await
                .context("connecting the events channel")?;
            events_stream.set_nodelay(true)?;
            let mut events = Connection::new("events", events_stream);
            events.encrypt(channel_keys(&shared, Channel::Events, Side::Server)?);
            events
        }
    };
    let sink = if options.uinput {
        Sink::Uinput(Uinput::create(display.width, display.height)?)
    } else {
        Sink::Log
    };
    let force_key_frame = Arc::new(AtomicBool::new(false));
    let (session_tx, mut session_rx) = mpsc::unbounded_channel();
    // The tunnel waits passively for the head unit's first iAPSendMessage.
    let (tunnel_in, mut tunnel_out, tunnel_task) = match tunnel_identity(&options, &device_id) {
        Some(identity) => {
            let (in_tx, in_rx) = mpsc::unbounded_channel();
            let (out_tx, out_rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(tunnel::run(identity, options.tunnel_order, in_rx, out_tx));
            (Some(in_tx), Some(out_rx), Some(task))
        }
        None => (None, None, None),
    };
    let mut events_task = tokio::spawn(events_loop(
        events,
        EventsContext {
            modes: modes.clone(),
            devices,
            tracker: Tracker::default(),
            sink,
            force_key_frame: force_key_frame.clone(),
            session: session_tx,
            tunnel_in,
        },
    ));
    info!(event_port, "step 8: events channel connected");

    // 9. Keep-alive.
    let keep_alive_to = at_port(keep_alive_port.map_or(receiver.port(), |p| p as u16));
    let keep_alive_socket = UdpSocket::bind(local_any).await?;
    let mut keep_alive_task = tokio::spawn(keep_alive(keep_alive_socket, keep_alive_to));
    info!(to = %keep_alive_to, "step 9: keep-alives started");

    // 10. Screen stream setup.
    let stream_id: i64 = rand::thread_rng().gen_range(1..=i64::MAX);
    let request = screen_setup_request(stream_id, &display.uuid);
    let response = plist_request(&mut control, "SETUP", "/", &request).await?;
    let data_port = screen_data_port(&response)?;
    info!(stream_id, data_port, "step 10: screen stream set up");

    // 11. Screen connection.
    let screen = TcpStream::connect(at_port(data_port as u16))
        .await
        .context("connecting the screen stream")?;
    screen.set_nodelay(true)?;
    let screen_keys = channel_keys(
        &shared,
        Channel::Screen {
            stream_connection_id: stream_id as u64,
        },
        Side::Client,
    )?;
    info!(data_port, "step 11: screen stream connected");

    // Media audio: a format from /info, and a source command.
    let audio_format = options.audio_cmd.as_ref().and_then(|_| {
        let format = audio::choose_audio_format(
            get_array(&info, "audioFormats"),
            audio::MEDIA,
            audio::MAIN_AUDIO_STREAM,
            &audio::SUPPORTED,
        );
        match format {
            Some(bits) => info!(format = bits, "audio: media format from /info"),
            None => {
                warn!("audio: /info offers no PCM 48 kHz stereo for media; no sound this session")
            }
        }
        format
    });
    let audio_source = match (&options.audio_cmd, audio_format) {
        (Some(command), Some(_)) => Some(audio::AudioSource::spawn(command)?),
        _ => None,
    };

    // 12. RECORD.
    control.request("RECORD", "/", &[], None, &[]).await?;
    let record_at = tokio::time::Instant::now();
    info!("step 12: RECORD accepted");

    // Field experiment (2026-11-24, a real iPhone with the Peugeot): CARPLAY_SCREEN_SUSPEND=1
    // suspends the screen stream when the head unit takes the screen and sets it up again on
    // requestUI (libs/session "Answering changeModes").
    let screen_suspend = std::env::var_os("CARPLAY_SCREEN_SUSPEND").is_some_and(|v| v == "1");
    if screen_suspend {
        info!("screen: suspend on (CARPLAY_SCREEN_SUSPEND=1)");
    }
    let (screen_control, screen_control_rx) = mpsc::unbounded_channel();
    let mut session = Session {
        control,
        modes: modes.clone(),
        force_key_frame: force_key_frame.clone(),
        shared,
        receiver,
        local_any,
        screen_stream_id: stream_id,
        display_uuid: display.uuid.clone(),
        screen_control,
        screen_suspended: false,
        screen_borrowed: false,
        audio_format,
        audio_source,
        audio: None,
        audio_failed: false,
    };

    // 15. Modes: the screen after RECORD, then main audio when sound is on.
    if options.take_screen {
        session.phone_take(MAIN_SCREEN, "after RECORD").await;
    } else {
        info!("modes: not taking the screen (--take-screen off)");
    }
    if session.audio_format.is_some() {
        session.phone_take(MAIN_AUDIO, "sound on").await;
        // 16. The media audio stream.
        session.update_audio().await;
    }

    // 13. Video. `{width}` and `{height}` in the command become the display's size.
    let (width, height) = (display.width, display.height);
    info!(width, height, "display size from /info");
    let video_cmd = options
        .video_cmd
        .replace("{width}", &display.width.to_string())
        .replace("{height}", &display.height.to_string());
    let mut video_task = tokio::spawn(video::stream(
        screen,
        screen_keys.write_key,
        video::StreamOptions {
            command: video_cmd,
            width: display.width,
            height: display.height,
            config_flags: options.config_flags,
            stats_file: options.stats_file.clone(),
        },
        force_key_frame,
        screen_control_rx,
    ));
    info!("step 13: video streaming started");
    app_events::session_running(&car_events.as_car());
    if let Some(on) = info.get("nightMode").and_then(Value::as_boolean) {
        app_events::night_mode(on);
    }

    // 14. Feedback, until something ends. 17. The tunnel and disableBluetooth.
    let mut feedback = tokio::time::interval(FEEDBACK_EVERY);
    feedback.tick().await;
    let mut sigterm = signal(SignalKind::terminate())?;
    let mut feedbacks: u64 = 0;
    let tunnel_on = tunnel_task.is_some();
    let mut bluetooth_disabled = !tunnel_on;
    // Field switches: CARPLAY_DISABLE_BT_AFTER=<seconds after RECORD> (0 sends it at once) and
    // CARPLAY_DISABLE_BT_LOWER=1 (the address in lower case, as a phone writes it elsewhere).
    let disable_after = std::env::var("CARPLAY_DISABLE_BT_AFTER")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .map_or(DISABLE_BLUETOOTH_AFTER, Duration::from_secs_f64);
    let disable_deadline = record_at + disable_after;
    let disable_command = {
        let mut command = tunnel::disable_bluetooth(&device_id);
        if std::env::var_os("CARPLAY_DISABLE_BT_LOWER").is_some_and(|v| v == "1")
            && let Some(params) = command
                .as_dictionary_mut()
                .and_then(|d| d.get_mut("params"))
                .and_then(Value::as_dictionary_mut)
        {
            params.insert(
                "deviceID".into(),
                Value::String(device_id.to_ascii_lowercase()),
            );
        }
        command
    };
    let outcome: Result<()> = loop {
        tokio::select! {
            _ = feedback.tick() => {
                if let Err(e) = session.control.request("POST", "/feedback", &[], None, &[]).await {
                    break Err(e.context("feedback"));
                }
                feedbacks += 1;
                if feedbacks == 1 {
                    info!("step 14: feedback accepted, session running");
                } else {
                    debug!(feedbacks, "feedback accepted");
                }
            }
            Some(event) = session_rx.recv() => match event {
                SessionEvent::ModesChanged => {
                    // Field switch (2026-11-23): some head units may wait for a modesChanged
                    // notification after their own changeModes. libs/session says to send
                    // none; CARPLAY_MODES_NOTIFY=1 sends the new state.
                    let notify = std::env::var_os("CARPLAY_MODES_NOTIFY").is_some_and(|v| v == "1");
                    if notify {
                        let view = session.modes.lock().expect("modes lock").view();
                        info!("modes: notifying the head unit of the state after its changeModes");
                        session.command(&modes::modes_changed(view), "modesChanged").await;
                    }
                    let (borrow_over, suspend, resume) = {
                        let modes = session.modes.lock().expect("modes lock");
                        let borrowed = screen_borrowed(&modes);
                        let over = screen_suspend && session.screen_borrowed && !borrowed;
                        session.screen_borrowed = borrowed;
                        (
                            over,
                            suspends_screen(screen_suspend, session.screen_suspended, &modes),
                            resumes_screen(screen_suspend, session.screen_suspended, &modes),
                        )
                    };
                    if borrow_over {
                        // The Peugeot ends its reversing camera borrow with an unborrow or a
                        // take of its own, and shows nothing until the phone takes the screen
                        // back (2026-11-29, libs/session "Answering changeModes").
                        info!("screen: borrow over, taking the screen back");
                        session.phone_take(MAIN_SCREEN, "end of a borrow").await;
                        if session.screen_suspended
                            && session.modes.lock().expect("modes lock").phone_has(MAIN_SCREEN)
                        {
                            if let Err(e) = session.resume_screen().await {
                                warn!("screen: still suspended, setting the stream up again failed: {e:#}");
                            }
                        }
                        session.force_key_frame.store(true, Ordering::Relaxed);
                    } else if suspend {
                        if !notify {
                            let view = session.modes.lock().expect("modes lock").view();
                            session.command(&modes::modes_changed(view), "modesChanged").await;
                        }
                        info!(since_record = ?record_at.elapsed(), "screen: suspending");
                        session.suspend_screen().await;
                    } else if resume {
                        info!("screen: resuming (head unit gave the screen back)");
                        if let Err(e) = session.resume_screen().await {
                            warn!("screen: still suspended, setting the stream up again failed: {e:#}");
                        }
                        session.force_key_frame.store(true, Ordering::Relaxed);
                    }
                    session.update_audio().await
                }
                SessionEvent::RequestUi => {
                    session.phone_take(MAIN_SCREEN, "requestUI").await;
                    if session.screen_suspended {
                        if session.modes.lock().expect("modes lock").phone_has(MAIN_SCREEN) {
                            if let Err(e) = session.resume_screen().await {
                                warn!("screen: still suspended, setting the stream up again failed: {e:#}");
                            }
                        } else {
                            info!("screen: still suspended (take refused)");
                        }
                    }
                    session.force_key_frame.store(true, Ordering::Relaxed);
                }
                SessionEvent::HeadUnitDisabledBluetooth => {
                    // Do not send one back; the car drops Bluetooth itself.
                    bluetooth_disabled = true;
                }
            },
            Some(out) = recv_some(&mut tunnel_out) => match out {
                TunnelOut::Packet(data) => {
                    session.command(&tunnel::iap_send_message(&data), "iAPSendMessage").await;
                }
                TunnelOut::Ready if !bluetooth_disabled => {
                    info!("tunnel: exchange done, sending disableBluetooth");
                    session.command(&disable_command, "disableBluetooth").await;
                    bluetooth_disabled = true;
                }
                TunnelOut::Ready => {}
            },
            _ = tokio::time::sleep_until(disable_deadline), if !bluetooth_disabled => {
                info!(after = ?disable_after, "tunnel: no finished exchange after RECORD, sending disableBluetooth anyway");
                session.command(&disable_command, "disableBluetooth").await;
                bluetooth_disabled = true;
            }
            r = finished_opt(&mut session.audio) => {
                warn!("audio: stream stopped: {:#}", r.err().unwrap_or_else(|| anyhow!("ended")));
                session.audio_failed = true;
            }
            r = finished(&mut events_task) => break r.context("events channel"),
            r = finished(&mut video_task) => break r.context("video"),
            r = finished(&mut timing_task) => break r.context("timing"),
            r = finished(&mut keep_alive_task) => break r.context("keep-alive"),
            _ = tokio::signal::ctrl_c() => break Ok(()),
            _ = sigterm.recv() => break Ok(()),
        }
    };
    match &outcome {
        Ok(()) => {
            info!("stopping: tearing the streams down");
            let stopping = async {
                session.stop_audio("end of session").await;
                if session.screen_suspended {
                    info!("screen: suspended, no screen stream to tear down");
                    return Ok(Dictionary::new());
                }
                plist_request(
                    &mut session.control,
                    "TEARDOWN",
                    "/",
                    &screen_teardown_request(),
                )
                .await
            };
            let sent = tokio::time::timeout(Duration::from_secs(1), stopping).await;
            if !matches!(sent, Ok(Ok(_))) {
                warn!("TEARDOWN was not answered");
            }
        }
        Err(e) => warn!("session ended: {e:#}"),
    }
    if let Some(task) = session.audio.take() {
        task.abort();
    }
    if let Some(task) = tunnel_task {
        task.abort();
    }
    for task in [events_task, video_task, timing_task, keep_alive_task] {
        task.abort();
    }
    outcome
}

/// What the events socket says about the car, from `/info`.
struct CarInfo {
    name: Option<String>,
    model: Option<String>,
    manufacturer: Option<String>,
    width: u32,
    height: u32,
    width_mm: Option<i64>,
    height_mm: Option<i64>,
    max_fps: Option<i64>,
    right_hand_drive: Option<bool>,
}

impl CarInfo {
    fn as_car(&self) -> app_events::Car<'_> {
        app_events::Car {
            name: self.name.as_deref(),
            model: self.model.as_deref(),
            manufacturer: self.manufacturer.as_deref(),
            width: self.width,
            height: self.height,
            width_mm: self.width_mm,
            height_mm: self.height_mm,
            max_fps: self.max_fps,
            right_hand_drive: self.right_hand_drive,
        }
    }
}

fn car_for_events(info: &Dictionary, display: &Display) -> CarInfo {
    let raw = get_array(info, "displays")
        .iter()
        .filter_map(Value::as_dictionary)
        .find(|d| get_str(d, "uuid") == Some(display.uuid.as_str()));
    let text = |key| get_str(info, key).map(str::to_owned);
    CarInfo {
        name: text("name"),
        model: text("model"),
        manufacturer: text("manufacturer"),
        width: display.width,
        height: display.height,
        width_mm: raw.and_then(|d| get_int(d, "widthPhysical")),
        height_mm: raw.and_then(|d| get_int(d, "heightPhysical")),
        max_fps: raw.and_then(|d| get_int(d, "maxFPS")),
        right_hand_drive: info.get("rightHandDrive").and_then(Value::as_boolean),
    }
}

/// The tunnel's phone identity, or `None` with the tunnel off.
fn tunnel_identity(options: &Options, device_id: &str) -> Option<PhoneIdentity> {
    if !options.tunnel {
        info!("tunnel: off (--no-tunnel); iAPSendMessage is only logged");
        return None;
    }
    match PhoneIdentity::new("carscreen", device_id) {
        Ok(identity) => Some(identity),
        Err(e) => {
            warn!("tunnel: off: {e}");
            None
        }
    }
}

async fn recv_some<T>(rx: &mut Option<mpsc::UnboundedReceiver<T>>) -> Option<T> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn finished_opt(handle: &mut Option<JoinHandle<Result<()>>>) -> Result<()> {
    let Some(task) = handle else {
        return std::future::pending().await;
    };
    let result = finished(task).await;
    *handle = None;
    result
}

/// The control channel and what the session loop changes through it.
struct Session {
    control: Connection,
    modes: Arc<Mutex<Modes>>,
    force_key_frame: Arc<AtomicBool>,
    shared: [u8; 32],
    receiver: SocketAddr,
    local_any: SocketAddr,
    screen_stream_id: i64,
    display_uuid: String,
    /// Pauses and resumes the video task's screen connection.
    screen_control: mpsc::UnboundedSender<ScreenControl>,
    /// The screen stream is torn down until `requestUI` (`CARPLAY_SCREEN_SUSPEND`).
    screen_suspended: bool,
    /// The head unit borrowed the main screen at the last `changeModes`.
    screen_borrowed: bool,
    /// The media format, when sound is on.
    audio_format: Option<u64>,
    audio_source: Option<audio::AudioSource>,
    /// The packet sender while the audio stream is set up.
    audio: Option<JoinHandle<Result<()>>>,
    /// The head unit refused the audio SETUP, or sending failed: no more tries.
    audio_failed: bool,
}

impl Session {
    /// Sends a command on the control channel; a failure is logged, and a
    /// dead channel shows up at the next feedback.
    async fn command(&mut self, body: &Value, what: &str) -> bool {
        match plist_request(&mut self.control, "POST", "/command", body).await {
            Ok(_) => {
                if what == "iAPSendMessage" {
                    trace!("{what} accepted");
                } else {
                    info!("{what} accepted");
                }
                true
            }
            Err(e) => {
                warn!("{what} failed: {e:#}");
                false
            }
        }
    }

    /// The phone's own take of `resource`, announced with `modesChanged`.
    async fn phone_take(&mut self, resource: i64, why: &str) -> bool {
        let name = if resource == MAIN_SCREEN {
            "screen"
        } else {
            "audio"
        };
        let (before, view, after) = {
            let mut modes = self.modes.lock().expect("modes lock");
            let before = modes.summary();
            let view = modes.phone_take(resource);
            (before, view, modes.summary())
        };
        match view {
            Some(params) => {
                info!("modes: phone takes the {name} ({why}): {before} -> {after}");
                self.command(&modes::modes_changed(params), "modesChanged")
                    .await
            }
            None => {
                info!(
                    "modes: phone take of the {name} ({why}) refused by the head unit's constraints; {before}"
                );
                false
            }
        }
    }

    /// Stops the video, closes the screen connection and tears the screen stream down; the
    /// rest of the session goes on.
    async fn suspend_screen(&mut self) {
        info!("screen: suspended (head unit took the screen)");
        self.screen_suspended = true;
        let (closed, closed_rx) = oneshot::channel();
        if self
            .screen_control
            .send(ScreenControl::Suspend { closed })
            .is_err()
            || !matches!(
                tokio::time::timeout(SCREEN_CLOSE_WAIT, closed_rx).await,
                Ok(Ok(()))
            )
        {
            warn!("screen: the video task did not confirm closing the connection");
        }
        match plist_request(
            &mut self.control,
            "TEARDOWN",
            "/",
            &screen_teardown_request(),
        )
        .await
        {
            Ok(response) => info!(response = ?response, "screen: TEARDOWN accepted"),
            Err(e) => warn!("screen: TEARDOWN failed: {e:#}"),
        }
    }

    /// Sets the screen stream up again with a new id and keys and hands the new connection
    /// to the video task. No second RECORD.
    async fn resume_screen(&mut self) -> Result<()> {
        info!("screen: resuming on requestUI");
        let stream_id = new_stream_id(self.screen_stream_id);
        let request = screen_setup_request(stream_id, &self.display_uuid);
        let response = plist_request(&mut self.control, "SETUP", "/", &request).await?;
        let data_port = screen_data_port(&response)?;
        info!(
            stream_id,
            data_port, "screen: new SETUP, dataPort {data_port}"
        );
        let mut to = self.receiver;
        to.set_port(u16::try_from(data_port).context("screen dataPort")?);
        let screen = connect_retry(to, "screen")
            .await
            .context("connecting the screen stream")?;
        screen.set_nodelay(true)?;
        let keys = channel_keys(
            &self.shared,
            Channel::Screen {
                stream_connection_id: stream_id as u64,
            },
            Side::Client,
        )?;
        self.screen_control
            .send(ScreenControl::Resume {
                screen,
                key: keys.write_key,
            })
            .map_err(|_| anyhow!("the video task is gone"))?;
        self.screen_stream_id = stream_id;
        self.screen_suspended = false;
        Ok(())
    }

    /// Sets the audio stream up or tears it down to follow who has main audio.
    async fn update_audio(&mut self) {
        if self.audio_format.is_none() {
            return;
        }
        let audio = self.modes.lock().expect("modes lock").audio;
        if self.audio.is_some() && audio.user != CONTROLLER {
            self.stop_audio("the head unit has main audio").await;
            return;
        }
        if self.audio.is_some() || self.audio_failed {
            return;
        }
        // Spec choice: an untaken main audio is the phone's to take again.
        if audio.user == NOBODY && !self.phone_take(MAIN_AUDIO, "main audio unclaimed").await {
            return;
        }
        if self.modes.lock().expect("modes lock").phone_has(MAIN_AUDIO) {
            self.start_audio().await;
        }
    }

    async fn start_audio(&mut self) {
        match self.setup_audio().await {
            Ok(task) => self.audio = Some(task),
            Err(e) => {
                warn!("audio: no sound this session: {e:#}");
                self.audio_failed = true;
            }
        }
    }

    async fn setup_audio(&mut self) -> Result<JoinHandle<Result<()>>> {
        let format = self.audio_format.context("no audio format")?;
        let buffer = self
            .audio_source
            .as_ref()
            .map(|s| s.buffer.clone())
            .context("no audio source")?;
        let socket = UdpSocket::bind(self.local_any).await?;
        let control = UdpSocket::bind(self.local_any).await?;
        let control_port = control.local_addr()?.port();
        let stream_id = loop {
            let id: i64 = rand::thread_rng().gen_range(1..=i64::MAX);
            if id != self.screen_stream_id {
                break id;
            }
        };
        let mut setup = audio::AudioSetup::media(stream_id, format, control_port);
        let response = match plist_request(&mut self.control, "SETUP", "/", &setup.request()?).await
        {
            Ok(response) => response,
            Err(e) => {
                // Guess from libs/session: a head unit may want `spf`.
                warn!("audio: SETUP refused ({e:#}); retrying with spf 352");
                setup.spf = Some(i64::from(audio::FRAMES_PER_PACKET));
                plist_request(&mut self.control, "SETUP", "/", &setup.request()?).await?
            }
        };
        info!(response = ?response, "audio: SETUP response");
        let data_port = get_array(&response, "streams")
            .iter()
            .filter_map(Value::as_dictionary)
            .find(|s| get_int(s, "type").is_none_or(|t| t == audio::MAIN_AUDIO_STREAM))
            .and_then(|s| get_int(s, "dataPort"))
            .context("audio SETUP response has no dataPort")?;
        let key = channel_keys(
            &self.shared,
            Channel::Screen {
                stream_connection_id: stream_id as u64,
            },
            Side::Client,
        )?
        .write_key;
        let mut to = self.receiver;
        to.set_port(u16::try_from(data_port).context("audio dataPort")?);
        info!(
            stream_id,
            data_port, control_port, format, "step 16: audio stream set up"
        );
        Ok(tokio::spawn(audio::send_packets(
            socket, control, to, key, buffer,
        )))
    }

    async fn stop_audio(&mut self, why: &str) {
        let Some(task) = self.audio.take() else {
            return;
        };
        info!("audio: stopping ({why})");
        task.abort();
        // Let the receiver play what it has buffered.
        tokio::time::sleep(Duration::from_millis(audio::LATENCY_MS as u64)).await;
        match plist_request(
            &mut self.control,
            "TEARDOWN",
            "/",
            &audio::teardown_request(),
        )
        .await
        {
            Ok(_) => info!("audio: stream torn down"),
            Err(e) => warn!("audio: TEARDOWN failed: {e:#}"),
        }
    }
}

/// The default state directory, `~/.local/state/carscreen/sender`
/// (or under `$XDG_STATE_HOME`).
pub fn default_state_dir() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => {
            PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".local/state")
        }
    };
    Ok(base.join("carscreen/sender"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streams(body: &Value) -> &Dictionary {
        body.as_dictionary().unwrap()["streams"].as_array().unwrap()[0]
            .as_dictionary()
            .unwrap()
    }

    #[test]
    fn suspends_only_when_the_head_unit_takes_a_running_screen() {
        let mut modes = Modes::from_info(None);
        assert!(
            !suspends_screen(true, false, &modes),
            "phone has the screen"
        );
        modes.screen.user = ACCESSORY;
        modes.screen.owner = ACCESSORY;
        assert!(suspends_screen(true, false, &modes));
        assert!(!suspends_screen(false, false, &modes), "switch off");
        assert!(!suspends_screen(true, true, &modes), "already suspended");
        // Borrowed from the phone (reversing camera): the stream keeps running.
        modes.screen.owner = CONTROLLER;
        assert!(!suspends_screen(true, false, &modes), "borrow");
    }

    #[test]
    fn a_borrow_is_the_head_unit_using_the_phones_screen() {
        let mut modes = Modes::from_info(None);
        assert!(!screen_borrowed(&modes));
        modes.screen.user = ACCESSORY;
        assert!(screen_borrowed(&modes));
        modes.screen.owner = ACCESSORY;
        assert!(!screen_borrowed(&modes), "a take");
    }

    #[test]
    fn resumes_when_the_head_unit_gives_the_screen_back() {
        let mut modes = Modes::from_info(None);
        assert!(modes.phone_has(MAIN_SCREEN));
        assert!(resumes_screen(true, true, &modes));
        assert!(!resumes_screen(true, false, &modes), "not suspended");
        assert!(!resumes_screen(false, true, &modes), "switch off");
        modes.screen.user = ACCESSORY;
        assert!(
            !resumes_screen(true, true, &modes),
            "head unit still has it"
        );
    }

    #[test]
    fn teardown_names_the_screen_stream_only() {
        let body = screen_teardown_request();
        assert_eq!(
            body.as_dictionary().unwrap()["streams"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let stream = streams(&body);
        assert_eq!(stream.len(), 1);
        assert_eq!(get_int(stream, "type"), Some(110));
    }

    #[test]
    fn setup_again_uses_a_new_stream_id() {
        let first = 42;
        let id = new_stream_id(first);
        assert_ne!(id, first);
        assert!(id >= 1);
        let body = screen_setup_request(id, "DISPLAY-UUID");
        let stream = streams(&body);
        assert_eq!(get_int(stream, "type"), Some(110));
        assert_eq!(get_int(stream, "streamConnectionID"), Some(id));
        assert_eq!(get_int(stream, "latencyMs"), Some(75));
        assert_eq!(get_str(stream, "uuid"), Some("DISPLAY-UUID"));
        let response = dict([(
            "streams",
            Value::Array(vec![dict([("type", int(110)), ("dataPort", int(7001))])]),
        )]);
        assert_eq!(
            screen_data_port(response.as_dictionary().unwrap()).unwrap(),
            7001
        );
        assert!(screen_data_port(&Dictionary::new()).is_err());
    }
}
