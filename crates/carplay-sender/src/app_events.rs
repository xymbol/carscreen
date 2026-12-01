//! What carscreen tells apps about the car and the session: a local socket sending one JSON
//! object per line (libs/events/SPEC.md). Off unless [`start`] was called; every publishing
//! function is then a no-op.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

pub const VERSION: &str = "0.1.0";
/// Lines a client may fall behind before it is dropped.
const BACKLOG: usize = 256;
/// Kinds kept for the snapshot a new client gets, in the order it gets them.
const SNAPSHOT: [&str; 5] = ["session", "night_mode", "location", "vehicle", "link"];

struct Hub {
    path: PathBuf,
    tx: broadcast::Sender<String>,
    state: Mutex<State>,
}

/// Kinds that come about once a second and go stale after `STALE_AFTER` seconds of silence.
const PERIODIC: [&str; 3] = ["location", "vehicle", "link"];
const STALE_AFTER: f64 = 3.0;

#[derive(Default)]
struct State {
    latest: BTreeMap<&'static str, String>,
    /// For each periodic kind: when it was last published, and whether that was a stale event.
    periodic: BTreeMap<&'static str, (f64, bool)>,
    night_mode: Option<bool>,
    nmea: Nmea,
}

static HUB: OnceLock<Hub> = OnceLock::new();

/// The default socket: `$XDG_RUNTIME_DIR/carscreen/events.sock`.
pub fn default_path() -> PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })));
    runtime.join("carscreen").join("events.sock")
}

/// Starts serving `path`. A failure is logged and the sender runs without the socket.
pub async fn start(path: &Path) {
    match listen(path) {
        Ok(listener) => {
            let (tx, _) = broadcast::channel(BACKLOG);
            let hub = Hub {
                path: path.to_owned(),
                tx,
                state: Mutex::default(),
            };
            if HUB.set(hub).is_err() {
                warn!("events socket: already started");
                return;
            }
            info!(path = %path.display(), "events socket: listening");
            tokio::spawn(accept(listener));
            tokio::spawn(watch_stale());
        }
        Err(e) => warn!("events socket: off: {e:#}"),
    }
}

fn listen(path: &Path) -> Result<UnixListener> {
    if let Some(dir) = path.parent() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
    }
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            anyhow::bail!("{} is served by another process", path.display());
        }
        std::fs::remove_file(path).with_context(|| format!("removing stale {}", path.display()))?;
    }
    UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))
}

async fn accept(listener: UnixListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(serve(stream));
            }
            Err(e) => {
                warn!("events socket: accept failed: {e}");
                return;
            }
        }
    }
}

async fn serve(mut stream: UnixStream) {
    let Some(hub) = HUB.get() else { return };
    // Subscribe before taking the snapshot, so nothing falls between them.
    let mut rx = hub.tx.subscribe();
    let mut first = line("hello", json!({"version": VERSION, "source": "carscreen"}));
    {
        let state = hub.state.lock().expect("events state");
        for kind in SNAPSHOT {
            if let Some(l) = state.latest.get(kind) {
                first.push_str(l);
            }
        }
    }
    debug!("events socket: client connected");
    if stream.write_all(first.as_bytes()).await.is_err() {
        return;
    }
    loop {
        match rx.recv().await {
            Ok(l) => {
                if stream.write_all(l.as_bytes()).await.is_err() {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Lagged(n)) => {
                info!(behind = n, "events socket: client too slow, dropped");
                break;
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
    debug!("events socket: client gone");
}

/// One event line: `event`, `t`, then `fields`, ending in a newline.
fn line(kind: &str, fields: Value) -> String {
    let mut object = Map::new();
    object.insert("event".into(), kind.into());
    object.insert("t".into(), json!((crate::stats::now() * 1000.0).round() / 1000.0));
    if let Value::Object(fields) = fields {
        object.extend(fields);
    }
    let mut s = Value::Object(object).to_string();
    s.push('\n');
    s
}

fn publish(kind: &'static str, fields: Value) {
    let Some(hub) = HUB.get() else { return };
    let stale = fields.get("stale") == Some(&Value::Bool(true));
    let l = line(kind, fields);
    {
        let mut state = hub.state.lock().expect("events state");
        if SNAPSHOT.contains(&kind) {
            state.latest.insert(kind, l.clone());
        }
        if PERIODIC.contains(&kind) {
            state.periodic.insert(kind, (crate::stats::now(), stale));
        }
    }
    // No receivers is fine.
    let _ = hub.tx.send(l);
}

/// Periodic kinds silent for longer than `STALE_AFTER` at `now` and not yet marked stale.
fn gone_stale(periodic: &BTreeMap<&'static str, (f64, bool)>, now: f64) -> Vec<&'static str> {
    periodic
        .iter()
        .filter(|(_, (at, stale))| !stale && now - at > STALE_AFTER)
        .map(|(kind, _)| *kind)
        .collect()
}

/// The stale event for a periodic kind: speeds and rates 0, the rest null (libs/events).
fn stale_fields(kind: &str) -> Value {
    match kind {
        "vehicle" => json!({"speed_kmh": 0.0, "gear": null, "stale": true}),
        "location" => json!({
            "source": "car", "fix": false, "lat": null, "lon": null, "alt_m": null,
            "speed_kmh": 0.0, "course_deg": null, "sats": null, "hdop": null, "utc": null,
            "stale": true,
        }),
        _ => json!({"fps": 0.0, "mbps": 0.0, "rtt_ms": null, "stale": true}),
    }
}

async fn watch_stale() {
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tick.tick().await;
        let Some(hub) = HUB.get() else { return };
        let kinds = gone_stale(
            &hub.state.lock().expect("events state").periodic,
            crate::stats::now(),
        );
        for kind in kinds {
            publish(kind, stale_fields(kind));
        }
    }
}

pub fn is_on() -> bool {
    HUB.get().is_some()
}

/// What `session` says about the car, from `/info`.
pub struct Car<'a> {
    pub name: Option<&'a str>,
    pub model: Option<&'a str>,
    pub manufacturer: Option<&'a str>,
    pub width: u32,
    pub height: u32,
    pub width_mm: Option<i64>,
    pub height_mm: Option<i64>,
    pub max_fps: Option<i64>,
    pub right_hand_drive: Option<bool>,
}

pub fn session_running(car: &Car) {
    publish(
        "session",
        json!({
            "state": "running",
            "protocol": "carplay",
            "car": {"name": car.name, "model": car.model, "manufacturer": car.manufacturer},
            "screen": {
                "width": car.width, "height": car.height,
                "width_mm": car.width_mm, "height_mm": car.height_mm, "max_fps": car.max_fps,
            },
            "right_hand_drive": car.right_hand_drive,
        }),
    );
}

/// Publishes `stopped`, gives clients a moment to read it, and removes the socket file.
pub async fn stop() {
    let Some(hub) = HUB.get() else { return };
    publish("session", json!({"state": "stopped"}));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let _ = std::fs::remove_file(&hub.path);
}

/// Night mode, published only when it changes.
pub fn night_mode(on: bool) {
    let Some(hub) = HUB.get() else { return };
    let changed = {
        let mut state = hub.state.lock().expect("events state");
        let changed = state.night_mode != Some(on);
        state.night_mode = Some(on);
        changed
    };
    if changed {
        publish("night_mode", json!({"on": on}));
    }
}

/// NMEA sentences from the car, in order.
pub fn nmea(sentences: &[String]) {
    let Some(hub) = HUB.get() else { return };
    let out: Vec<(&'static str, Value)> = {
        let mut state = hub.state.lock().expect("events state");
        sentences.iter().filter_map(|s| state.nmea.feed(s)).collect()
    };
    for (kind, fields) in out {
        publish(kind, fields);
    }
}

/// One interval of the video stream.
pub fn link(frames: u64, bytes: u64, seconds: f64, rtt_us: Option<u32>) {
    if !is_on() || seconds <= 0.0 {
        return;
    }
    let round = |v: f64, places: i32| {
        let f = 10f64.powi(places);
        (v * f).round() / f
    };
    publish(
        "link",
        json!({
            "fps": round(frames as f64 / seconds, 1),
            "mbps": round(bytes as f64 * 8.0 / 1e6 / seconds, 2),
            "rtt_ms": rtt_us.map(|us| round(us as f64 / 1000.0, 1)),
        }),
    );
}

/// Turns NMEA sentences into `location` and `vehicle` fields (libs/events "Parsing NMEA").
#[derive(Debug, Default)]
pub struct Nmea {
    gga: Option<(String, Gga)>,
}

#[derive(Debug, Clone, Copy)]
struct Gga {
    alt_m: Option<f64>,
    sats: Option<u64>,
    hdop: Option<f64>,
}

/// The fields of a checked sentence, without `$`, checksum and talker: (`RMC`, fields).
fn fields(sentence: &str) -> Option<(String, Vec<&str>)> {
    let body = sentence.strip_prefix('$')?;
    let (body, sum) = body.rsplit_once('*')?;
    let want = u8::from_str_radix(sum.trim(), 16).ok()?;
    if body.bytes().fold(0, |a, b| a ^ b) != want {
        debug!("events: NMEA sentence with a bad checksum dropped");
        return None;
    }
    let mut parts = body.split(',');
    let kind = parts.next()?;
    // Standard sentences carry a two-letter talker; proprietary ones start with P.
    let kind = if kind.starts_with('P') || kind.len() <= 3 {
        kind
    } else {
        &kind[2..]
    };
    Some((kind.to_owned(), parts.collect()))
}

fn num(field: Option<&&str>) -> Option<f64> {
    field.filter(|f| !f.is_empty())?.parse().ok()
}

/// `ddmm.mmmm` or `dddmm.mmmm` with its hemisphere, in decimal degrees.
fn coordinate(value: Option<&&str>, hemisphere: Option<&&str>) -> Option<f64> {
    let raw: f64 = num(value)?;
    let degrees = (raw / 100.0).trunc();
    let mut v = degrees + (raw - degrees * 100.0) / 60.0;
    match *hemisphere? {
        "S" | "W" => v = -v,
        "N" | "E" => {}
        _ => return None,
    }
    Some((v * 1e7).round() / 1e7)
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn utc(time: Option<&&str>, date: Option<&&str>) -> Option<String> {
    let (time, date) = (*time?, *date?);
    if time.len() < 6 || date.len() != 6 || !time[..6].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!(
        "20{}-{}-{}T{}:{}:{}Z",
        &date[4..6],
        &date[2..4],
        &date[0..2],
        &time[0..2],
        &time[2..4],
        &time[4..6]
    ))
}

impl Nmea {
    /// Feeds one sentence; returns an event's kind and fields when it completes one.
    pub fn feed(&mut self, sentence: &str) -> Option<(&'static str, Value)> {
        let (kind, f) = fields(sentence)?;
        match kind.as_str() {
            "GGA" => {
                self.gga = Some((
                    sentence.to_owned(),
                    Gga {
                        alt_m: num(f.get(8)),
                        sats: f.get(6).and_then(|s| s.parse().ok()),
                        hdop: num(f.get(7)),
                    },
                ));
                None
            }
            "RMC" => {
                let fix = f.get(1) == Some(&"A");
                let gga = self.gga.as_ref().map(|(_, g)| *g);
                let mut nmea: Vec<String> = self.gga.iter().map(|(s, _)| s.clone()).collect();
                nmea.push(sentence.to_owned());
                let when_fixed = |v: Option<f64>| if fix { v } else { None };
                Some((
                    "location",
                    json!({
                        "source": "car",
                        "fix": fix,
                        "lat": when_fixed(coordinate(f.get(2), f.get(3))),
                        "lon": when_fixed(coordinate(f.get(4), f.get(5))),
                        "alt_m": gga.and_then(|g| g.alt_m),
                        "speed_kmh": when_fixed(num(f.get(6)).map(|k| round1(k * 1.852))),
                        "course_deg": when_fixed(num(f.get(7))),
                        "sats": gga.and_then(|g| g.sats),
                        "hdop": gga.and_then(|g| g.hdop),
                        "utc": utc(f.first(), f.get(8)),
                        "nmea": nmea,
                    }),
                ))
            }
            "PASCD" => {
                let samples: usize = f.get(4)?.parse().ok()?;
                let speed = if samples > 0 {
                    num(f.get(4 + 2 * samples)).map(|ms| round1(ms * 3.6))
                } else {
                    None
                };
                let gear = f.get(2).filter(|g| !g.is_empty()).copied();
                // Parked, the car keeps repeating the last speed it measured (libs/events).
                let speed = if gear == Some("P") { speed.map(|_| 0.0) } else { speed };
                Some((
                    "vehicle",
                    json!({"speed_kmh": speed, "gear": gear, "nmea": sentence}),
                ))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A synthetic fix at the Obelisco in Buenos Aires, a public landmark.
    const GGA: &str = "$GPGGA,123519.00,3436.2220,S,05822.8960,W,1,09,0.9,25.0,M,15.0,M,,*57";
    const RMC: &str = "$GPRMC,123519.00,A,3436.2220,S,05822.8960,W,27.0,084.4,291126,,,A*64";

    // The cases in libs/events "Test cases".
    #[test]
    fn gga_then_rmc_makes_a_location() {
        let mut n = Nmea::default();
        assert_eq!(n.feed(GGA), None);
        let (kind, v) = n.feed(RMC).unwrap();
        assert_eq!(kind, "location");
        assert_eq!(
            v,
            json!({
                "source": "car", "fix": true, "lat": -34.6037, "lon": -58.3816, "alt_m": 25.0,
                "speed_kmh": 50.0, "course_deg": 84.4, "sats": 9, "hdop": 0.9,
                "utc": "2026-11-29T12:35:19Z", "nmea": [GGA, RMC],
            })
        );
    }

    #[test]
    fn rmc_without_a_fix() {
        let (_, v) = Nmea::default()
            .feed("$GPRMC,123520.00,V,,,,,,,291126,,,N*75")
            .unwrap();
        assert_eq!(v["fix"], json!(false));
        for key in ["lat", "lon", "speed_kmh", "course_deg", "alt_m", "sats", "hdop"] {
            assert_eq!(v[key], Value::Null, "{key}");
        }
        assert_eq!(v["utc"], json!("2026-11-29T12:35:20Z"));
    }

    #[test]
    fn bad_checksum_and_lone_gga_give_nothing() {
        let mut n = Nmea::default();
        assert_eq!(n.feed(&GGA.replace("*57", "*00")), None);
        assert_eq!(n.feed(GGA), None);
    }

    #[test]
    fn pascd_makes_a_vehicle_event() {
        let s = "$PASCD,1000.500,C,D,0,1,0.00,13.889*7E";
        let (kind, v) = Nmea::default().feed(s).unwrap();
        assert_eq!(kind, "vehicle");
        assert_eq!(v, json!({"speed_kmh": 50.0, "gear": "D", "nmea": s}));
        // As both cars sent it parked.
        let (_, v) = Nmea::default()
            .feed("$PASCD,28676.526,C,P,0,1,0.00,0.000*69")
            .unwrap();
        assert_eq!(v["speed_kmh"], json!(0.0));
        assert_eq!(v["gear"], json!("P"));
        // Parked with a held sample from before stopping (Peugeot, 2026-11-29).
        let (_, v) = Nmea::default().feed("$PASCD,30723.271,C,P,0,1,0.00,1.939*66").unwrap();
        assert_eq!(v["speed_kmh"], json!(0.0));
    }

    #[test]
    fn kinds_go_stale_once_after_three_quiet_seconds() {
        let mut periodic = BTreeMap::new();
        periodic.insert("vehicle", (100.0, false));
        periodic.insert("location", (102.0, false));
        periodic.insert("link", (90.0, true));
        assert!(gone_stale(&periodic, 103.0).is_empty());
        assert_eq!(gone_stale(&periodic, 103.5), vec!["vehicle"]);
        assert_eq!(gone_stale(&periodic, 106.0), vec!["location", "vehicle"]);
        assert_eq!(stale_fields("vehicle")["speed_kmh"], json!(0.0));
        assert_eq!(stale_fields("location")["fix"], json!(false));
        assert_eq!(stale_fields("link")["fps"], json!(0.0));
        assert_eq!(stale_fields("link")["stale"], json!(true));
    }

    #[test]
    fn lines_carry_event_and_time() {
        let l = line("night_mode", json!({"on": true}));
        assert!(l.ends_with('\n'));
        let v: Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["event"], "night_mode");
        assert_eq!(v["on"], true);
        assert!(v["t"].as_f64().unwrap() > 1.7e9);
    }

    #[tokio::test]
    async fn serves_hello_snapshot_and_live_events() {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let dir = std::env::temp_dir().join(format!("carscreen-events-{}", std::process::id()));
        let path = dir.join("events.sock");
        start(&path).await;
        night_mode(true);
        night_mode(true); // unchanged: not sent again
        let stream = UnixStream::connect(&path).await.unwrap();
        let mut lines = BufReader::new(stream).lines();
        let next = |l: Option<String>| serde_json::from_str::<Value>(&l.unwrap()).unwrap();
        assert_eq!(next(lines.next_line().await.unwrap())["event"], "hello");
        assert_eq!(next(lines.next_line().await.unwrap())["on"], true);
        night_mode(false);
        assert_eq!(next(lines.next_line().await.unwrap())["on"], false);
        nmea(&[GGA.into(), RMC.into()]);
        assert_eq!(next(lines.next_line().await.unwrap())["event"], "location");
        stop().await;
        assert_eq!(next(lines.next_line().await.unwrap())["state"], "stopped");
        assert!(!path.exists());
        let _ = std::fs::remove_dir(&dir);
    }
}
