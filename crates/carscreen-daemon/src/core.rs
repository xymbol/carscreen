//! The control state and its commands (libs/control/SPEC.md), without any I/O of its own.
//!
//! The core owns the state, answers requests and publishes snapshots. What it cannot know by
//! itself (a pairing code, a car connecting, the picture coming up) comes in as [`Outside`]
//! events, from the real backend or, with `--simulate`, from stdin. What it wants done goes to
//! a [`Backend`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

pub const VERSION: &str = "0.1.1";
/// A client this many lines behind is disconnected (the spec's 256).
pub const BACKLOG: usize = 256;

const FEATURES: &[(&str, &[&str])] = &[
    ("sound", &["on", "off"]),
    ("touch", &["on", "off"]),
    ("location", &["on", "off", "auto"]),
    ("events", &["on", "off", "auto"]),
    ("night_sync", &["on", "off"]),
];
const DEFAULTS: &[(&str, &str)] = &[
    ("sound", "on"),
    ("touch", "on"),
    ("location", "auto"),
    ("events", "on"),
    ("night_sync", "on"),
];
/// Features that keep their value until the next session (spec: "pending").
const WAIT_FOR_NEXT_SESSION: &[&str] = &["sound", "touch"];
const APP_COMMANDS: &[&str] = &["hello", "get_state", "hold", "release"];
const USER_COMMANDS: &[&str] = &[
    "set_auto_connect", "pair_start", "pair_accept", "pair_reject", "pair_cancel", "connect",
    "disconnect", "take_screen", "forget_car", "rename_car", "set_feature", "set_themes",
];
const RUNNING: &[&str] = &["found", "connecting", "on_screen", "borrowed", "stopping"];
const PAIRING_ACTIVE: &[&str] = &["discoverable", "confirm", "finishing"];
const PAIR_SECONDS: f64 = 120.0;
const CONFIRM_SECONDS: f64 = 30.0;
const RESULT_SECONDS: f64 = 10.0;

pub fn now() -> f64 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    (t * 1000.0).round() / 1000.0
}

/// A known car, as kept across restarts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Car {
    pub id: String,
    pub name: String,
    /// The name the car gave over Bluetooth; `rename_car` with `null` goes back to it.
    pub own_name: String,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default = "carplay")]
    pub protocols: Vec<String>,
    #[serde(default)]
    pub last_seen: Option<f64>,
    /// Field switches this car needs, passed to the session (AGENTS.md "Peugeot facts").
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

fn carplay() -> Vec<String> {
    vec!["carplay".into()]
}

/// Everything the daemon keeps across restarts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub auto_connect: bool,
    #[serde(default)]
    pub cars: Vec<Car>,
    #[serde(default)]
    pub features: BTreeMap<String, String>,
    #[serde(default = "day_theme")]
    pub day_theme: String,
    #[serde(default = "night_theme")]
    pub night_theme: String,
}

fn day_theme() -> String {
    "Flexoki Light".into()
}
fn night_theme() -> String {
    "Tokyo Night".into()
}

impl Default for Store {
    fn default() -> Self {
        Store {
            auto_connect: false,
            cars: Vec::new(),
            features: BTreeMap::new(),
            day_theme: day_theme(),
            night_theme: night_theme(),
        }
    }
}

impl Store {
    /// A store from a partial `state` as in tests.yaml `given`.
    pub fn from_given(given: &Value) -> Store {
        let mut store = Store {
            auto_connect: given["auto_connect"].as_bool().unwrap_or(false),
            ..Store::default()
        };
        if let Some(cars) = given["cars"].as_array() {
            for c in cars {
                let name = c["name"].as_str().unwrap_or("").to_string();
                store.cars.push(Car {
                    id: c["id"].as_str().unwrap_or("").to_string(),
                    own_name: name.clone(),
                    name,
                    address: c["address"].as_str().map(str::to_string),
                    protocols: c["protocols"]
                        .as_array()
                        .map(|p| p.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                        .unwrap_or_else(carplay),
                    last_seen: c["last_seen"].as_f64(),
                    env: BTreeMap::new(),
                });
            }
        }
        if let Some(features) = given["features"].as_object() {
            for (name, f) in features {
                if let Some(s) = f["setting"].as_str() {
                    store.features.insert(name.clone(), s.to_string());
                }
            }
        }
        store
    }
}

/// What the daemon learns from outside. The `--simulate` names are tests.yaml's `daemon` steps.
#[derive(Clone, Debug, PartialEq)]
pub enum Outside {
    PairingCode { code: String, car_name: String },
    Paired { id: String, name: String, protocols: Vec<String>, address: Option<String> },
    /// The pairing ended without the user: the car refused, the bond failed, no answer.
    PairingFailed { reason: String },
    /// A known car connected over Bluetooth and auto-connect may start a session.
    CarFound { car: String },
    /// A session the backend started on its own (auto-connect) is under way with this car.
    CarConnecting { car: String },
    ScreenOn { protocol: Option<String>, screen: Value },
    Borrowed,
    Unborrowed,
    SessionEnded,
    Error { code: String, message: String },
    Uplink(Value),
    /// A new `detail` line for the running session.
    Detail(String),
}

impl Outside {
    /// Parses one `daemon` step (`{"borrowed": true}`, `{"car_found": {"car": "c1"}}`, ...).
    pub fn from_sim(v: &Value) -> Vec<Outside> {
        let mut out = Vec::new();
        let Some(obj) = v.as_object() else { return out };
        for (kind, arg) in obj {
            let s = |k: &str| arg[k].as_str().unwrap_or("").to_string();
            out.push(match kind.as_str() {
                "pairing_code" => Outside::PairingCode {
                    code: match &arg["code"] {
                        Value::String(c) => c.clone(),
                        other => other.to_string(),
                    },
                    car_name: s("car_name"),
                },
                "paired" => {
                    let car = &arg["car"];
                    Outside::Paired {
                        id: car["id"].as_str().unwrap_or("").into(),
                        name: car["name"].as_str().unwrap_or("").into(),
                        protocols: car["protocols"]
                            .as_array()
                            .map(|p| p.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                            .unwrap_or_else(carplay),
                        address: car["address"].as_str().map(str::to_string),
                    }
                }
                "pairing_failed" => Outside::PairingFailed { reason: s("reason") },
                "car_found" => Outside::CarFound { car: s("car") },
                "screen_on" => Outside::ScreenOn {
                    protocol: arg["protocol"].as_str().map(str::to_string),
                    screen: arg["screen"].clone(),
                },
                "borrowed" => Outside::Borrowed,
                "unborrowed" => Outside::Unborrowed,
                "session_ended" => Outside::SessionEnded,
                "error" => Outside::Error { code: s("code"), message: s("message") },
                "uplink" => Outside::Uplink(arg.clone()),
                other => {
                    tracing::warn!("unknown simulated event {other}");
                    continue;
                }
            });
        }
        out
    }
}

/// What a session needs to start.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub car: String,
    pub address: Option<String>,
    /// The feature switches and the car's own, as environment for the session.
    pub env: BTreeMap<String, String>,
}

/// What the backend should be doing besides commands, given after every change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Want {
    /// Auto-connect: wait for these cars, most recently seen first.
    pub wait_for: Vec<Plan>,
    /// A pairing is going on (`discoverable`, `confirm` or `finishing`): what a session started
    /// for it gets, with no car yet.
    pub pairing: Option<Plan>,
    /// Night sync with (day, night) themes.
    pub night_sync: Option<(String, String)>,
    /// A session is under way: keep the computer awake.
    pub stay_awake: bool,
    pub left_alone: Option<String>,
}

pub trait Backend: Send {
    /// Starts a session now (the `connect` command).
    fn start(&mut self, plan: Plan) -> Result<(), String>;
    /// Ends the session; the backend reports `SessionEnded` when it is undone.
    fn stop(&mut self);
    fn take_screen(&mut self) -> Result<(), String>;
    fn pair_start(&mut self) -> Result<(), String>;
    fn pair_answer(&mut self, accept: bool);
    fn pair_cancel(&mut self);
    /// Removes the car's pairing.
    fn forget(&mut self, car: &Car);
    /// Brings the background work in line with `want`.
    fn reconcile(&mut self, want: &Want);
    /// Called once a second: whatever the backend has learned since.
    fn poll(&mut self) -> Vec<Outside>;
    /// Whether the car's Bluetooth link is up, if the backend can tell.
    fn car_connected(&mut self, _car: &Car) -> Option<bool> {
        None
    }
    /// Whether a session is still being undone (for a clean shutdown).
    fn busy(&self) -> bool {
        false
    }
}

/// The backend for `--simulate`: everything comes from stdin, nothing is driven.
pub struct NoBackend;

impl Backend for NoBackend {
    fn start(&mut self, _plan: Plan) -> Result<(), String> {
        Ok(())
    }
    fn stop(&mut self) {}
    fn take_screen(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn pair_start(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn pair_answer(&mut self, _accept: bool) {}
    fn pair_cancel(&mut self) {}
    fn forget(&mut self, _car: &Car) {}
    fn reconcile(&mut self, _want: &Want) {}
    fn poll(&mut self) -> Vec<Outside> {
        Vec::new()
    }
}

struct Conn {
    tx: mpsc::Sender<String>,
    client: String,
    role: String,
    introduced: bool,
    holds: BTreeSet<String>,
}

#[derive(Clone, Debug)]
struct Session {
    state: String,
    detail: String,
    since: f64,
    protocol: Option<String>,
    car: Option<(String, String)>,
    screen: Option<Value>,
    error: Option<(String, String)>,
}

impl Session {
    fn off() -> Session {
        Session {
            state: "off".into(),
            detail: String::new(),
            since: now(),
            protocol: None,
            car: None,
            screen: None,
            error: None,
        }
    }
}

#[derive(Clone, Debug)]
struct Pairing {
    state: String,
    fields: Map<String, Value>,
    token: u64,
}

/// Timers the core sets for itself.
#[derive(Clone, Copy, Debug)]
pub enum Timer {
    /// The pairing step with this token ran out.
    PairingTimeout(u64),
    /// The `done` or `failed` result with this token has been shown long enough.
    PairingClear(u64),
}

struct Failure {
    code: &'static str,
    message: String,
}

fn fail(code: &'static str, message: impl Into<String>) -> Failure {
    Failure { code, message: message.into() }
}

pub struct Core {
    pub store: Store,
    conns: BTreeMap<u64, Conn>,
    session: Session,
    pairing: Option<Pairing>,
    uplink: Value,
    applied: BTreeMap<String, String>,
    left_alone: Option<String>,
    last_sent: Option<String>,
    next_token: u64,
    backend: Box<dyn Backend>,
    timers: mpsc::UnboundedSender<(f64, Timer)>,
    /// Set when the store changed and should be saved.
    pub store_dirty: bool,
    /// Shutting down: the backend is asked for nothing more (no new auto-connect run).
    stopping: bool,
    ticks: u64,
}

impl Core {
    pub fn new(store: Store, backend: Box<dyn Backend>, timers: mpsc::UnboundedSender<(f64, Timer)>) -> Core {
        let mut core = Core {
            store,
            conns: BTreeMap::new(),
            session: Session::off(),
            pairing: None,
            uplink: json!({"kind": "none"}),
            applied: BTreeMap::new(),
            left_alone: None,
            last_sent: None,
            next_token: 1,
            backend,
            timers,
            store_dirty: false,
            stopping: false,
            ticks: 0,
        };
        core.reconcile();
        core
    }

    pub fn set_uplink(&mut self, uplink: Value) {
        self.uplink = uplink;
    }

    // State

    fn setting(&self, feature: &str) -> String {
        self.store
            .features
            .get(feature)
            .cloned()
            .unwrap_or_else(|| DEFAULTS.iter().find(|(f, _)| *f == feature).unwrap().1.to_string())
    }

    fn running(&self) -> bool {
        RUNNING.contains(&self.session.state.as_str())
    }

    fn pairing_active(&self) -> bool {
        self.pairing.as_ref().is_some_and(|p| PAIRING_ACTIVE.contains(&p.state.as_str()))
    }

    fn holders(&self, feature: &str) -> Vec<String> {
        self.conns
            .values()
            .filter(|c| c.holds.contains(feature) || (feature == "events" && c.holds.contains("location")))
            .map(|c| c.client.clone())
            .collect()
    }

    fn takes_auto(feature: &str) -> bool {
        FEATURES.iter().any(|(f, values)| *f == feature && values.contains(&"auto"))
    }

    pub fn feature_active(&self, feature: &str) -> bool {
        let setting = self.setting(feature);
        if Self::takes_auto(feature) {
            setting == "on" || (setting == "auto" && !self.holders(feature).is_empty())
        } else if WAIT_FOR_NEXT_SESSION.contains(&feature) && self.running() {
            self.applied.get(feature).map(String::as_str) == Some("on")
        } else {
            setting == "on"
        }
    }

    fn feature_state(&self, feature: &str) -> Value {
        let setting = self.setting(feature);
        let mut f = Map::new();
        f.insert("setting".into(), json!(setting));
        f.insert("active".into(), json!(self.feature_active(feature)));
        if Self::takes_auto(feature) {
            f.insert("held_by".into(), json!(self.holders(feature)));
        } else if WAIT_FOR_NEXT_SESSION.contains(&feature)
            && self.running()
            && self.applied.get(feature) != Some(&setting)
        {
            f.insert("pending".into(), json!(true));
        }
        if feature == "night_sync" {
            f.insert("day_theme".into(), json!(self.store.day_theme));
            f.insert("night_theme".into(), json!(self.store.night_theme));
        }
        Value::Object(f)
    }

    pub fn snapshot(&self) -> Value {
        let s = &self.session;
        let session = json!({
            "state": s.state,
            "detail": s.detail,
            "since": s.since,
            "protocol": s.protocol,
            "car": s.car.as_ref().map(|(id, name)| json!({"id": id, "name": name})),
            "screen": s.screen,
            "error": s.error.as_ref().map(|(code, message)| json!({"code": code, "message": message})),
        });
        let mut cars: Vec<&Car> = self.store.cars.iter().collect();
        cars.sort_by(|a, b| b.last_seen.unwrap_or(0.0).total_cmp(&a.last_seen.unwrap_or(0.0)));
        let cars: Vec<Value> = cars
            .iter()
            .map(|c| json!({"id": c.id, "name": c.name, "protocols": c.protocols, "last_seen": c.last_seen}))
            .collect();
        let pairing = self.pairing.as_ref().map(|p| {
            let mut m = p.fields.clone();
            m.insert("state".into(), json!(p.state));
            Value::Object(m)
        });
        let features: Map<String, Value> =
            FEATURES.iter().map(|(f, _)| (f.to_string(), self.feature_state(f))).collect();
        json!({
            "auto_connect": self.store.auto_connect,
            "session": session,
            "cars": cars,
            "pairing": pairing,
            "uplink": self.uplink,
            "features": features,
        })
    }

    fn state_event(&self) -> Value {
        let mut msg = Map::new();
        msg.insert("event".into(), json!("state"));
        msg.insert("t".into(), json!(now()));
        if let Value::Object(snap) = self.snapshot() {
            msg.extend(snap);
        }
        Value::Object(msg)
    }

    /// Sends a `state` to every client if anything changed since the last one.
    pub fn publish(&mut self) {
        let key = self.snapshot().to_string();
        if self.last_sent.as_deref() == Some(key.as_str()) {
            return;
        }
        self.last_sent = Some(key);
        let line = self.state_event().to_string();
        let ids: Vec<u64> = self.conns.keys().copied().collect();
        for id in ids {
            self.send_line(id, line.clone());
        }
        self.reconcile();
    }

    fn send_line(&mut self, id: u64, line: String) {
        let Some(conn) = self.conns.get(&id) else { return };
        if conn.tx.try_send(line).is_err() {
            tracing::warn!(id, "client fell behind or went away; disconnecting it");
            self.conns.remove(&id);
        }
    }

    fn send(&mut self, id: u64, msg: Value) {
        self.send_line(id, msg.to_string());
    }

    // The session

    fn set_session(&mut self, state: &str) {
        self.session.state = state.into();
        self.session.since = now();
        self.session.error = None;
        self.session.detail = match state {
            "found" => "car found".into(),
            "connecting" => "connecting to the car".into(),
            "on_screen" => match &self.session.screen {
                Some(s) if s["width"].is_number() => {
                    format!("on the car screen, {}x{}", s["width"], s["height"])
                }
                _ => "on the car screen".into(),
            },
            "borrowed" => "the car is using its screen".into(),
            "stopping" => "stopping".into(),
            _ => String::new(),
        };
    }

    fn start_session(&mut self, car: &Car, state: &str) {
        self.applied = WAIT_FOR_NEXT_SESSION.iter().map(|f| (f.to_string(), self.setting(f))).collect();
        self.session = Session::off();
        self.session.car = Some((car.id.clone(), car.name.clone()));
        self.set_session(state);
    }

    fn end_session(&mut self) {
        if let Some((id, _)) = &self.session.car {
            let t = now();
            if let Some(car) = self.store.cars.iter_mut().find(|c| &c.id == id) {
                car.last_seen = Some(t);
                self.store_dirty = true;
            }
        }
        self.session = Session::off();
    }

    /// The environment a session with `car` gets from the features (AGENTS.md switches).
    fn plan(&self, car: &Car) -> Plan {
        let flag = |on: bool| if on { "1" } else { "0" }.to_string();
        let mut env = car.env.clone();
        env.insert("AUDIO".into(), flag(self.setting("sound") == "on"));
        env.insert("TOUCH".into(), flag(self.setting("touch") == "on"));
        // The car's GPS is asked for unless the user turned it off, so an app that holds it
        // mid-session gets it at once (the session cannot start it later).
        env.insert("CARPLAY_LOCATION".into(), flag(self.setting("location") != "off"));
        let events = self.setting("events") != "off" || self.feature_active("night_sync");
        env.insert("CARSCREEN_EVENTS".into(), flag(events));
        Plan { car: car.id.clone(), address: car.address.clone(), env }
    }

    fn want(&self) -> Want {
        let mut wait_for: Vec<Plan> = Vec::new();
        if self.store.auto_connect && self.session.state == "off" {
            let mut cars: Vec<&Car> = self
                .store
                .cars
                .iter()
                .filter(|c| c.address.is_some() && self.left_alone.as_ref() != Some(&c.id))
                .collect();
            cars.sort_by(|a, b| b.last_seen.unwrap_or(0.0).total_cmp(&a.last_seen.unwrap_or(0.0)));
            wait_for = cars.into_iter().map(|c| self.plan(c)).collect();
        }
        let pairing = self.pairing_active().then(|| {
            let mut plan = self.plan(&Car {
                id: String::new(),
                name: String::new(),
                own_name: String::new(),
                address: None,
                protocols: carplay(),
                last_seen: None,
                env: default_car_env(),
            });
            plan.car = String::new();
            plan
        });
        Want {
            wait_for,
            pairing,
            night_sync: self
                .feature_active("night_sync")
                .then(|| (self.store.day_theme.clone(), self.store.night_theme.clone())),
            stay_awake: self.running() && self.session.state != "stopping",
            left_alone: self.left_alone.clone(),
        }
    }

    fn reconcile(&mut self) {
        let want = if self.stopping { Want::default() } else { self.want() };
        self.backend.reconcile(&want);
    }

    // Pairing

    fn token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    fn later(&self, seconds: f64, timer: Timer) {
        let _ = self.timers.send((seconds, timer));
    }

    fn pairing_ends(&mut self, state: &str, fields: Map<String, Value>) {
        let token = self.token();
        self.pairing = Some(Pairing { state: state.into(), fields, token });
        self.later(RESULT_SECONDS, Timer::PairingClear(token));
    }

    fn pairing_in(&self, states: &[&str]) -> Result<(), Failure> {
        match &self.pairing {
            Some(p) if states.contains(&p.state.as_str()) => Ok(()),
            _ => Err(fail("not_now", "no pairing in that step")),
        }
    }

    pub fn timer(&mut self, timer: Timer) {
        match timer {
            Timer::PairingTimeout(token) => {
                if self.pairing.as_ref().is_some_and(|p| {
                    p.token == token && (p.state == "discoverable" || p.state == "confirm")
                }) {
                    self.backend.pair_cancel();
                    let mut f = Map::new();
                    f.insert("reason".into(), json!("timeout"));
                    self.pairing_ends("failed", f);
                }
            }
            Timer::PairingClear(token) => {
                if self.pairing.as_ref().is_some_and(|p| p.token == token) {
                    self.pairing = None;
                }
            }
        }
        self.publish();
    }

    // Connections

    pub fn connect(&mut self, id: u64, tx: mpsc::Sender<String>) {
        self.conns.insert(
            id,
            Conn { tx, client: String::new(), role: "app".into(), introduced: false, holds: BTreeSet::new() },
        );
        self.send(id, json!({"event": "hello", "t": now(), "version": VERSION, "source": "carscreen"}));
        let state = self.state_event();
        self.send(id, state);
        self.last_sent = Some(self.snapshot().to_string());
    }

    pub fn close(&mut self, id: u64) {
        if self.conns.remove(&id).is_some() {
            self.publish();
        }
    }

    pub fn request(&mut self, id: u64, line: &str) {
        let mut reply = Map::new();
        reply.insert("event".into(), json!("reply"));
        reply.insert("t".into(), json!(now()));
        let req: Value = match serde_json::from_str::<Value>(line) {
            Ok(v @ Value::Object(_)) => v,
            _ => {
                reply.insert("cmd".into(), Value::Null);
                reply.insert("ok".into(), json!(false));
                reply.insert("error".into(), json!({"code": "bad_args", "message": "not a JSON object"}));
                self.send(id, Value::Object(reply));
                return;
            }
        };
        if let Some(rid) = req.get("id") {
            reply.insert("id".into(), rid.clone());
        }
        reply.insert("cmd".into(), req.get("cmd").cloned().unwrap_or(Value::Null));
        match self.command(id, &req) {
            Ok(extra) => {
                reply.insert("ok".into(), json!(true));
                reply.extend(extra);
            }
            Err(e) => {
                reply.insert("ok".into(), json!(false));
                reply.insert("error".into(), json!({"code": e.code, "message": e.message}));
            }
        }
        self.send(id, Value::Object(reply));
        self.publish();
    }

    fn find_car(&self, req: &Value) -> Result<Car, Failure> {
        let cid = req.get("car").and_then(Value::as_str).unwrap_or("");
        self.store
            .cars
            .iter()
            .find(|c| c.id == cid)
            .cloned()
            .ok_or_else(|| fail("bad_args", format!("unknown car {:?}", req.get("car"))))
    }

    fn command(&mut self, id: u64, req: &Value) -> Result<Map<String, Value>, Failure> {
        let cmd = req.get("cmd").and_then(Value::as_str).ok_or_else(|| fail("bad_args", "no cmd"))?;
        if !APP_COMMANDS.contains(&cmd) && !USER_COMMANDS.contains(&cmd) {
            return Err(fail("unknown_command", format!("unknown command {cmd}")));
        }
        let role = self.conns.get(&id).map(|c| c.role.clone()).unwrap_or_default();
        if USER_COMMANDS.contains(&cmd) && role != "user" {
            return Err(fail("forbidden", "apps may not change settings"));
        }
        let mut extra = Map::new();
        match cmd {
            "hello" => {
                let conn = self.conns.get(&id).ok_or_else(|| fail("not_now", "gone"))?;
                if conn.introduced {
                    return Err(fail("not_now", "hello was already sent"));
                }
                let role = req.get("role").map_or(Some("app"), Value::as_str);
                let client = req.get("client").map_or(Some(""), Value::as_str);
                let (Some(role @ ("app" | "user")), Some(client)) = (role, client) else {
                    return Err(fail("bad_args", "role is app or user, client a string"));
                };
                let conn = self.conns.get_mut(&id).unwrap();
                conn.introduced = true;
                conn.role = role.into();
                conn.client = client.into();
            }
            "get_state" => {
                extra.insert("state".into(), self.snapshot());
            }
            "hold" | "release" => {
                let feature = req.get("feature").and_then(Value::as_str).unwrap_or("");
                if !Self::takes_auto(feature) {
                    return Err(fail("bad_args", format!("{feature:?} cannot be held")));
                }
                let conn = self.conns.get_mut(&id).unwrap();
                if cmd == "hold" {
                    conn.holds.insert(feature.into());
                    extra.insert("active".into(), json!(self.feature_active(feature)));
                } else {
                    conn.holds.remove(feature);
                }
            }
            "set_auto_connect" => {
                let on = req.get("on").and_then(Value::as_bool).ok_or_else(|| fail("bad_args", "on is true or false"))?;
                if on && !self.store.auto_connect {
                    self.left_alone = None;
                }
                self.store.auto_connect = on;
                self.store_dirty = true;
            }
            "pair_start" => {
                if self.pairing_active() || self.running() {
                    return Err(fail("not_now", "a pairing or a session is going on"));
                }
                self.backend.pair_start().map_err(|m| fail("failed", m))?;
                let token = self.token();
                let mut f = Map::new();
                f.insert("until".into(), json!(now() + PAIR_SECONDS));
                self.pairing = Some(Pairing { state: "discoverable".into(), fields: f, token });
                self.later(PAIR_SECONDS, Timer::PairingTimeout(token));
            }
            "pair_accept" => {
                self.pairing_in(&["confirm"])?;
                let p = self.pairing.as_mut().unwrap();
                let name = p.fields.get("car_name").cloned().unwrap_or(json!(""));
                p.state = "finishing".into();
                p.fields = Map::new();
                p.fields.insert("car_name".into(), name);
                self.backend.pair_answer(true);
            }
            "pair_reject" => {
                self.pairing_in(&["confirm"])?;
                self.backend.pair_answer(false);
                let mut f = Map::new();
                f.insert("reason".into(), json!("rejected"));
                self.pairing_ends("failed", f);
            }
            "pair_cancel" => {
                self.pairing_in(PAIRING_ACTIVE)?;
                self.backend.pair_cancel();
                let mut f = Map::new();
                f.insert("reason".into(), json!("cancelled"));
                self.pairing_ends("failed", f);
            }
            "connect" => {
                let car = self.find_car(req)?;
                if self.running() || self.pairing_active() {
                    return Err(fail("not_now", "a session or a pairing is going on"));
                }
                let plan = self.plan(&car);
                self.backend.start(plan).map_err(|m| fail("failed", m))?;
                self.left_alone = None;
                self.start_session(&car, "connecting");
            }
            "disconnect" => match self.session.state.as_str() {
                "off" | "stopping" => return Err(fail("not_now", "no session")),
                "error" => self.session = Session::off(),
                _ => {
                    self.left_alone = self.session.car.as_ref().map(|(id, _)| id.clone());
                    self.backend.stop();
                    self.set_session("stopping");
                }
            },
            "take_screen" => {
                if self.session.state != "borrowed" {
                    return Err(fail("not_now", "the car has not borrowed its screen"));
                }
                self.backend.take_screen().map_err(|m| fail("failed", m))?;
            }
            "forget_car" => {
                let car = self.find_car(req)?;
                let in_session = self.session.car.as_ref().is_some_and(|(id, _)| id == &car.id);
                if in_session && self.running() && self.session.state != "stopping" {
                    self.backend.stop();
                    self.set_session("stopping");
                }
                self.backend.forget(&car);
                self.store.cars.retain(|c| c.id != car.id);
                if self.left_alone.as_ref() == Some(&car.id) {
                    self.left_alone = None;
                }
                self.store_dirty = true;
            }
            "rename_car" => {
                let car = self.find_car(req)?;
                let name = match req.get("name") {
                    None | Some(Value::Null) => car.own_name.clone(),
                    Some(Value::String(n)) if (1..=64).contains(&n.chars().count()) => n.clone(),
                    _ => return Err(fail("bad_args", "a name of 1 to 64 characters, or null")),
                };
                if let Some(c) = self.store.cars.iter_mut().find(|c| c.id == car.id) {
                    c.name = name.clone();
                }
                if let Some((id, n)) = self.session.car.as_mut()
                    && *id == car.id {
                        *n = name;
                    }
                self.store_dirty = true;
            }
            "set_feature" => {
                let feature = req.get("feature").and_then(Value::as_str).unwrap_or("");
                let value = req.get("value").and_then(Value::as_str).unwrap_or("");
                if !FEATURES.iter().any(|(f, values)| *f == feature && values.contains(&value)) {
                    return Err(fail("bad_args", format!("{feature:?} does not take {value:?}")));
                }
                self.store.features.insert(feature.into(), value.into());
                self.store_dirty = true;
            }
            "set_themes" => {
                let day = req.get("day").and_then(Value::as_str).unwrap_or("");
                let night = req.get("night").and_then(Value::as_str).unwrap_or("");
                if day.is_empty() || night.is_empty() {
                    return Err(fail("bad_args", "day and night theme names"));
                }
                self.store.day_theme = day.into();
                self.store.night_theme = night.into();
                self.store_dirty = true;
            }
            _ => unreachable!(),
        }
        Ok(extra)
    }

    // What the daemon learns from outside

    pub fn outside(&mut self, event: Outside) {
        let state = self.session.state.clone();
        match event {
            Outside::PairingCode { code, car_name } => {
                if let Some(p) = self.pairing.as_mut().filter(|p| p.state == "discoverable") {
                    p.state = "confirm".into();
                    p.fields.insert("until".into(), json!(now() + CONFIRM_SECONDS));
                    p.fields.insert("code".into(), json!(code));
                    p.fields.insert("car_name".into(), json!(car_name));
                    let token = p.token;
                    self.later(CONFIRM_SECONDS, Timer::PairingTimeout(token));
                }
            }
            Outside::Paired { id, name, protocols, address } => {
                if self.pairing.as_ref().is_some_and(|p| p.state == "finishing") {
                    self.store.cars.retain(|c| c.id != id);
                    self.store.cars.insert(
                        0,
                        Car {
                            id: id.clone(),
                            name: name.clone(),
                            own_name: name.clone(),
                            address,
                            protocols,
                            last_seen: None,
                            env: default_car_env(),
                        },
                    );
                    self.store_dirty = true;
                    let mut f = Map::new();
                    f.insert("car".into(), json!({"id": id, "name": name}));
                    self.pairing_ends("done", f);
                }
            }
            Outside::PairingFailed { reason } => {
                if self.pairing_active() {
                    let reason = match reason.as_str() {
                        "timeout" | "rejected" | "cancelled" => reason,
                        _ => "other".into(),
                    };
                    let mut f = Map::new();
                    f.insert("reason".into(), json!(reason));
                    self.pairing_ends("failed", f);
                }
            }
            Outside::CarFound { car } => {
                let known = self.store.cars.iter().find(|c| c.id == car).cloned();
                if let Some(c) = known
                    && self.store.auto_connect
                        && (state == "off" || state == "error")
                        && self.left_alone.as_ref() != Some(&c.id)
                    {
                        self.start_session(&c, "found");
                    }
            }
            Outside::CarConnecting { car } => {
                let known = self.store.cars.iter().find(|c| c.id == car).cloned();
                match known {
                    Some(c) if state == "off" || state == "error" => self.start_session(&c, "connecting"),
                    Some(_) if state == "found" => self.set_session("connecting"),
                    _ => {}
                }
            }
            Outside::ScreenOn { protocol, screen } => {
                if state == "found" || state == "connecting" {
                    self.session.protocol = protocol;
                    self.session.screen = (!screen.is_null()).then_some(screen);
                    self.set_session("on_screen");
                }
            }
            Outside::Borrowed => {
                if state == "on_screen" {
                    self.set_session("borrowed");
                }
            }
            Outside::Unborrowed => {
                if state == "borrowed" {
                    self.set_session("on_screen");
                }
            }
            Outside::SessionEnded => {
                if self.running() {
                    self.end_session();
                }
            }
            Outside::Error { code, message } => {
                if self.running() {
                    self.session.state = "error".into();
                    self.session.since = now();
                    self.session.detail = message.clone();
                    self.session.error = Some((if code.is_empty() { "other".into() } else { code }, message));
                } else {
                    tracing::info!(code, message, "error outside a session");
                }
            }
            Outside::Uplink(u) => self.uplink = u,
            Outside::Detail(d) => {
                if self.running() && self.session.state != "stopping" {
                    self.session.detail = d;
                }
            }
        }
        self.publish();
    }

    /// Once a second in the real daemon: the backend's news, and the left-alone check.
    pub fn tick(&mut self) {
        self.ticks += 1;
        for event in self.backend.poll() {
            self.outside(event);
        }
        if self.ticks.is_multiple_of(10)
            && let Some(id) = self.left_alone.clone() {
                let car = self.store.cars.iter().find(|c| c.id == id).cloned();
                let gone = match car {
                    Some(c) => self.backend.car_connected(&c) == Some(false),
                    None => true,
                };
                if gone && !self.running() {
                    tracing::info!(car = id, "car left; auto-connect may pick it again");
                    self.left_alone = None;
                }
            }
        self.publish();
        self.reconcile();
    }

    /// Ends the session for a shutdown.
    pub fn shutdown(&mut self) {
        self.stopping = true;
        self.backend.stop();
        self.backend.reconcile(&Want::default());
    }

    pub fn busy(&self) -> bool {
        self.backend.busy()
    }
}

/// The switch set that works on both cars tested so far (AGENTS.md "Peugeot facts"); new cars
/// start with it.
pub fn default_car_env() -> BTreeMap<String, String> {
    [
        ("CARPLAY_SCREEN_SUSPEND", "1"),
        ("CARPLAY_IAP2_ANSWERS", "stopped"),
        ("CARPLAY_CTRL_IPHONE", "1"),
        ("CARPLAY_EARLY_UPDATES", "1"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}
