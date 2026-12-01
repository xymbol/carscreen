//! The real backend: car sessions through `tools/car-test.sh`, the uplink, night sync and
//! Stay Awake.
//!
//! First version. A session is one `car-test.sh start` run; its progress comes from the
//! `status.json` it writes, from carplay-bluetooth's lines in `bluetooth.out` and from the
//! sender's log in its run folder, and a stop is the same SIGINT `car-test.sh stop` sends.
//! Auto-connect keeps one run waiting for all the cars; a pairing turns on new pairing in that
//! run (or starts one) through carplay-bluetooth's control FIFO, `bluetooth.in`
//! (libs/bluetooth "Several cars and new pairings"). Taking the screen back on demand needs a
//! change in `carplay-sender` first, so it answers `failed` for now.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::core::{Backend, Car, Outside, Plan, Store, Want, default_car_env};

/// How long one run may last; car-test.sh undoes itself afterwards and auto-connect starts
/// another.
const RUN_SECONDS: &str = "43200";
/// A waiting run that ends this soon is not restarted at once.
const QUICK_EXIT: Duration = Duration::from_secs(60);
const BACKOFF: Duration = Duration::from_secs(30);
const NIGHT_SYNC_RESTART: Duration = Duration::from_secs(5);
const RESIGNAL: Duration = Duration::from_secs(10);
/// A run that has just paired a new car keeps waiting for it this long, auto-connect or not:
/// some cars offer CarPlay only right after a first pairing.
const AFTER_PAIRING: Duration = Duration::from_secs(120);

pub fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"))
        .join("carscreen")
}

/// The id for a car known by its Bluetooth address. Clients treat it as opaque.
pub fn car_id(address: &str) -> String {
    format!("car-{}", address.replace(':', "").to_lowercase())
}

fn bluetooth_name(address: &str) -> Option<String> {
    let out = Command::new("bluetoothctl").args(["info", address]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find_map(|l| l.trim().strip_prefix("Alias: "))
        .or_else(|| text.lines().find_map(|l| l.trim().strip_prefix("Name: ")))
        .map(str::to_string)
}

/// Adds the cars `carplay-bluetooth` has reached the Wi-Fi details with (its `orders.json`)
/// to the store. Returns whether any was added.
pub fn import_cars(store: &mut Store) -> bool {
    let path = state_dir().join("bluetooth/orders.json");
    let Ok(text) = fs::read_to_string(&path) else { return false };
    let Ok(Value::Object(orders)) = serde_json::from_str::<Value>(&text) else { return false };
    let mut added = false;
    for address in orders.keys() {
        let address = address.to_uppercase();
        if store.cars.iter().any(|c| c.address.as_deref() == Some(address.as_str())) {
            continue;
        }
        let name = bluetooth_name(&address).unwrap_or_else(|| address.clone());
        tracing::info!(address, name, "imported a car carplay-bluetooth knows");
        store.cars.push(Car {
            id: car_id(&address),
            own_name: name.clone(),
            name,
            address: Some(address),
            protocols: vec!["carplay".into()],
            last_seen: None,
            env: default_car_env(),
        });
        added = true;
    }
    added
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// "on the car screen, 1060x480" to `{"width": 1060, "height": 480}`.
fn screen_from_detail(detail: &str) -> Value {
    let size = detail.rsplit(", ").next().unwrap_or("");
    match size.split_once('x').map(|(w, h)| (w.parse::<u32>(), h.parse::<u32>())) {
        Some((Ok(w), Ok(h))) => json!({"width": w, "height": h, "fps": null}),
        _ => Value::Null,
    }
}

/// The spec's error code for a run that ended while at `detail`.
fn error_code(detail: &str) -> &'static str {
    let d = detail.to_lowercase();
    if d.contains("bluetooth") || d.contains("wi-fi details") {
        "bluetooth"
    } else if d.contains("joining") {
        "car_wifi"
    } else if d.contains("receiver") || d.contains("invite") || d.contains("airplay") {
        "no_receiver"
    } else if d.contains("sender") || d.contains("car screen") {
        "stream"
    } else {
        "other"
    }
}

struct Run {
    child: Child,
    /// The car the session is with, once known ("" while a waiting run has several).
    car: String,
    /// The cars carplay-bluetooth accepts in this run: (id, address).
    cars: Vec<(String, String)>,
    /// Started in the background (auto-connect, pairing) and not yet past the car's Wi-Fi
    /// details.
    waiting: bool,
    /// New pairing is on in carplay-bluetooth.
    new_on: bool,
    /// The address of the new car waiting for the user's answer.
    pending_pair: Option<String>,
    keep_until: Option<Instant>,
    /// The car that handed over its Wi-Fi details (bluetooth.out's `wifi ... car=`).
    wifi_car: Option<String>,
    bt_pos: u64,
    /// The core has been told about this run (`CarConnecting`, or a `connect`).
    announced: bool,
    started: Instant,
    spawned_at: SystemTime,
    stop_requested: bool,
    /// When the last SIGINT went out; repeated while the run is still there.
    signalled: Option<Instant>,
    saw_found: bool,
    reached_screen: bool,
    status: (String, String),
    run_dir: Option<PathBuf>,
    log_pos: u64,
}

struct NightSync {
    child: Option<Child>,
    themes: (String, String),
    exited_at: Option<Instant>,
}

pub struct Real {
    repo: PathBuf,
    state: PathBuf,
    car_card: Option<String>,
    run: Option<Run>,
    /// Started once the current run has been undone.
    pending: Option<Plan>,
    backoff_until: Option<Instant>,
    outbox: Vec<Outside>,
    status_seen: String,
    night: Option<NightSync>,
    awake_token: Option<String>,
    uplink: Value,
    ticks: u64,
}

impl Real {
    pub fn new(repo: PathBuf) -> Real {
        let state = state_dir();
        let status_seen = fs::read_to_string(state.join("status.json")).unwrap_or_default();
        Real {
            repo,
            car_card: car_card(),
            run: None,
            pending: None,
            backoff_until: None,
            outbox: Vec::new(),
            status_seen,
            night: None,
            awake_token: None,
            uplink: Value::Null,
            ticks: 0,
            state,
        }
    }

    /// A car-test.sh run that is not ours.
    fn foreign_run(&self) -> Option<i32> {
        let pid = fs::read_to_string(self.state.join("car-test.pid")).ok()?.trim().parse::<i32>().ok()?;
        // SAFETY: signal 0 only checks that the process exists.
        (unsafe { libc::kill(pid, 0) } == 0).then_some(pid)
    }

    /// Starts a car-test.sh run for `cars` (id, address); none means only a new car.
    fn spawn(
        &mut self,
        car: &str,
        cars: Vec<(String, String)>,
        env: &BTreeMap<String, String>,
        waiting: bool,
        pair_new: bool,
    ) -> Result<(), String> {
        if let Some(pid) = self.foreign_run() {
            return Err(format!("a car test is already running (pid {pid}); stop it first"));
        }
        let target = if cars.is_empty() {
            "new".to_string()
        } else {
            cars.iter().map(|(_, a)| a.as_str()).collect::<Vec<_>>().join(",")
        };
        fs::create_dir_all(&self.state).map_err(|e| e.to_string())?;
        let out = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.state.join("daemon-car-test.out"))
            .map_err(|e| e.to_string())?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let child = Command::new(self.repo.join("tools/car-test.sh"))
            .args(["start", &target, RUN_SECONDS])
            .current_dir(&self.repo)
            .envs(env)
            .env("PAIR_NEW", if pair_new { "1" } else { "0" })
            // The car needs no internet, and the daemon keeps the computer awake itself.
            .env("NO_UPLINK", "1")
            .env("STAY_AWAKE", "0")
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()
            .map_err(|e| format!("could not start car-test.sh: {e}"))?;
        tracing::info!(target, waiting, pair_new, pid = child.id(), ?env, "session run started");
        self.run = Some(Run {
            child,
            car: car.to_string(),
            cars,
            waiting,
            new_on: pair_new,
            pending_pair: None,
            keep_until: None,
            wifi_car: None,
            bt_pos: 0,
            announced: !waiting,
            started: Instant::now(),
            spawned_at: SystemTime::now(),
            stop_requested: false,
            signalled: None,
            saw_found: false,
            reached_screen: false,
            status: (String::new(), String::new()),
            run_dir: None,
            log_pos: 0,
        });
        Ok(())
    }

    fn interrupt(run: &mut Run) {
        if !run.stop_requested {
            run.stop_requested = true;
            Self::signal(run);
            tracing::info!(car = run.car, "session run stopping");
        }
    }

    fn signal(run: &mut Run) {
        run.signalled = Some(Instant::now());
        // SAFETY: plain kill(2) on our own child.
        unsafe { libc::kill(run.child.id() as i32, libc::SIGINT) };
    }

    /// Sends carplay-bluetooth a control line through the run's FIFO. False while there is
    /// no FIFO or no reader yet; the caller tries again.
    fn control(run: &Run, line: &str) -> bool {
        let Some(dir) = &run.run_dir else { return false };
        let fifo = fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(dir.join("bluetooth.in"));
        match fifo.and_then(|mut f| f.write_all(format!("{line}\n").as_bytes())) {
            Ok(()) => {
                tracing::info!(line, "to carplay-bluetooth");
                true
            }
            Err(_) => false,
        }
    }

    /// carplay-bluetooth's stdout: pairings and which car handed over its Wi-Fi.
    fn poll_bluetooth(run: &mut Run, outbox: &mut Vec<Outside>) {
        let Some(dir) = &run.run_dir else { return };
        let Ok(mut f) = fs::File::open(dir.join("bluetooth.out")) else { return };
        if f.seek(SeekFrom::Start(run.bt_pos)).is_err() {
            return;
        }
        let mut buf = String::new();
        if f.read_to_string(&mut buf).is_err() {
            return;
        }
        let upto = buf.rfind('\n').map_or(0, |i| i + 1);
        run.bt_pos += upto as u64;
        for line in buf[..upto].lines() {
            let (kind, fields) = parse_line(line);
            let device = fields.get("device").map(|d| d.to_uppercase()).unwrap_or_default();
            let name = fields.get("name").cloned().filter(|n| !n.is_empty()).unwrap_or_else(|| device.clone());
            match kind {
                "pairing" => {
                    tracing::info!(device, name, "a new car asks to pair");
                    run.pending_pair = Some(device);
                    outbox.push(Outside::PairingCode {
                        code: fields.get("code").cloned().unwrap_or_default(),
                        car_name: name,
                    });
                }
                "paired" => {
                    tracing::info!(device, name, "paired a new car");
                    run.pending_pair = None;
                    let id = car_id(&device);
                    if !run.cars.iter().any(|(c, _)| *c == id) {
                        run.cars.push((id.clone(), device.clone()));
                    }
                    run.keep_until = Some(Instant::now() + AFTER_PAIRING);
                    outbox.push(Outside::Paired {
                        id,
                        name,
                        protocols: vec!["carplay".into()],
                        address: Some(device),
                    });
                }
                "pairing-failed" => {
                    tracing::info!(device, reason = fields.get("reason"), "pairing failed");
                    run.pending_pair = None;
                    outbox.push(Outside::PairingFailed {
                        reason: fields.get("reason").cloned().unwrap_or_default(),
                    });
                }
                "wifi" => {
                    if let Some(car) = fields.get("car").filter(|c| !c.is_empty()) {
                        let car = car.to_uppercase();
                        run.wifi_car = run
                            .cars
                            .iter()
                            .find(|(_, a)| a.eq_ignore_ascii_case(&car))
                            .map(|(id, _)| id.clone())
                            .or_else(|| Some(car_id(&car)));
                    }
                }
                _ => {}
            }
        }
    }

    fn poll_run(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        // The run's folder, once car-test.sh has made it.
        if run.run_dir.is_none() {
            run.run_dir = newest_run_dir(&self.state.join("car-test"), run.spawned_at);
        }
        Self::poll_bluetooth(run, &mut self.outbox);
        // status.json, written by car-test.sh at each step.
        let text = fs::read_to_string(self.state.join("status.json")).unwrap_or_default();
        if text != self.status_seen {
            self.status_seen = text.clone();
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                let s = v["state"].as_str().unwrap_or("").to_string();
                let d = v["detail"].as_str().unwrap_or("").to_string();
                tracing::info!(state = s, detail = d, "car-test status");
                if s != "off" {
                    run.status = (s.clone(), d.clone());
                }
                if run.waiting && !run.stop_requested {
                    if s == "found" {
                        run.saw_found = true;
                    } else if s == "connecting" && run.saw_found {
                        // The car that sent its Wi-Fi details; a carplay-bluetooth from before
                        // `car=` only served one.
                        let car = run.wifi_car.clone().or_else(|| run.cars.first().map(|(id, _)| id.clone()));
                        if let Some(car) = car {
                            run.waiting = false;
                            run.announced = true;
                            run.car = car.clone();
                            self.outbox.push(Outside::CarConnecting { car });
                        }
                    }
                }
                if run.announced && !run.stop_requested {
                    match s.as_str() {
                        "streaming" if !run.reached_screen => {
                            run.reached_screen = true;
                            self.outbox.push(Outside::ScreenOn {
                                protocol: Some("carplay".into()),
                                screen: screen_from_detail(&d),
                            });
                        }
                        "found" | "connecting" | "streaming" => self.outbox.push(Outside::Detail(d)),
                        _ => {}
                    }
                }
            }
        }
        // The sender's log: the car borrowing its screen and giving it back.
        if let Some(dir) = &run.run_dir
            && let Ok(mut f) = fs::File::open(dir.join("sender.log"))
                && f.seek(SeekFrom::Start(run.log_pos)).is_ok() {
                    let mut buf = String::new();
                    if f.read_to_string(&mut buf).is_ok() {
                        // Only whole lines; a partial last line is read again next time.
                        let upto = buf.rfind('\n').map_or(0, |i| i + 1);
                        run.log_pos += upto as u64;
                        for line in buf[..upto].lines().map(strip_ansi) {
                            if line.contains("screen: suspended (head unit took the screen)") {
                                self.outbox.push(Outside::Borrowed);
                            } else if line.contains("screen: resuming") {
                                self.outbox.push(Outside::Unborrowed);
                            }
                        }
                    }
                }
        // The run ending. car-test.sh ignores a repeated stop once its cleanup runs, so a stop
        // that was lost (bash drops a SIGINT that arrives while it waits on a command, before
        // its trap is set) is simply sent again.
        let Ok(Some(exit)) = run.child.try_wait() else {
            if run.stop_requested && run.signalled.is_some_and(|t| t.elapsed() >= RESIGNAL) {
                tracing::info!(car = run.car, "session run still there; stopping it again");
                Self::signal(run);
            }
            return;
        };
        let run = self.run.take().unwrap();
        tracing::info!(car = run.car, ?exit, status = ?run.status, dir = ?run.run_dir, "session run ended");
        let logs = run.run_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
        if run.stop_requested || !run.announced {
            if run.announced || self.pending.is_some() {
                self.outbox.push(Outside::SessionEnded);
            }
            if !run.announced && !run.stop_requested && run.started.elapsed() < QUICK_EXIT {
                tracing::warn!("waiting run ended quickly; waiting {BACKOFF:?} before the next");
                self.backoff_until = Some(Instant::now() + BACKOFF);
            }
        } else if run.status.0 == "error" || !exit.success() {
            let detail = &run.status.1;
            self.outbox.push(Outside::Error {
                code: error_code(detail).into(),
                message: format!("stopped at: {detail}. Logs: {logs}"),
            });
        } else {
            self.outbox.push(Outside::SessionEnded);
        }
        if let Some(plan) = self.pending.take()
            && let Err(e) = self.spawn_for(&plan) {
                self.outbox.push(Outside::Error { code: "other".into(), message: e });
            }
    }

    /// A run for one car, now (`connect`).
    fn spawn_for(&mut self, plan: &Plan) -> Result<(), String> {
        let address = plan.address.clone().ok_or("this car has no Bluetooth address")?;
        self.spawn(&plan.car, vec![(plan.car.clone(), address)], &plan.env, false, false)
    }

    fn poll_uplink(&mut self) {
        let uplink = uplink(self.car_card.as_deref());
        if uplink != self.uplink {
            tracing::info!(%uplink, "uplink");
            self.uplink = uplink.clone();
            self.outbox.push(Outside::Uplink(uplink));
        }
    }

    fn night_sync(&mut self, want: &Option<(String, String)>) {
        let Some(themes) = want else {
            if let Some(mut n) = self.night.take()
                && let Some(child) = n.child.as_mut() {
                    // SAFETY: plain kill(2) on our own child. Stopping it leaves the theme.
                    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
                    let _ = child.wait();
                }
            return;
        };
        if self.night.as_ref().is_some_and(|n| &n.themes != themes) {
            self.night_sync(&None);
        }
        let n = self.night.get_or_insert(NightSync { child: None, themes: themes.clone(), exited_at: None });
        if let Some(child) = n.child.as_mut()
            && let Ok(Some(exit)) = child.try_wait() {
                tracing::warn!(?exit, "night sync exited");
                n.child = None;
                n.exited_at = Some(Instant::now());
            }
        if n.child.is_none() && n.exited_at.is_none_or(|t| t.elapsed() >= NIGHT_SYNC_RESTART) {
            let log = fs::OpenOptions::new().create(true).append(true).open(self.state.join("night-sync.log"));
            let mut cmd = Command::new(self.repo.join("tools/night-sync.sh"));
            cmd.env("DAY_THEME", &themes.0)
                .env("NIGHT_THEME", &themes.1)
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            if let Ok(log) = log {
                cmd.stderr(log);
            }
            match cmd.spawn() {
                Ok(child) => n.child = Some(child),
                Err(e) => {
                    tracing::warn!("could not start night sync: {e}");
                    n.exited_at = Some(Instant::now());
                }
            }
        }
    }

    fn stay_awake(&mut self, on: bool) {
        // Omarchy's idle service skips the screensaver and lock while this file exists. Like
        // car-test.sh, write our own token and remove the file only if it is still ours.
        let home = std::env::var("HOME").unwrap_or_default();
        let file = Path::new(&home).join(".local/state/omarchy/indicators/stay-awake");
        match (&self.awake_token, on) {
            (None, true) if !file.exists() => {
                let token = format!("carscreen-daemon:{}", std::process::id());
                if let Some(dir) = file.parent() {
                    let _ = fs::create_dir_all(dir);
                }
                if fs::write(&file, format!("{token}\n")).is_ok() {
                    tracing::info!("Stay Awake on for the session");
                    self.awake_token = Some(token);
                }
            }
            (Some(token), false) => {
                if fs::read_to_string(&file).is_ok_and(|t| t.trim() == token) {
                    let _ = fs::remove_file(&file);
                    tracing::info!("Stay Awake off");
                }
                self.awake_token = None;
            }
            _ => {}
        }
    }

}

impl Backend for Real {
    fn start(&mut self, plan: Plan) -> Result<(), String> {
        if plan.address.is_none() {
            return Err("this car has no Bluetooth address".into());
        }
        match self.run.as_mut() {
            Some(run)
                if run.waiting
                    && !run.stop_requested
                    && run.cars.iter().any(|(id, _)| *id == plan.car) =>
            {
                // A background run already accepts this car: keep it.
                run.waiting = false;
                run.announced = true;
                run.car = plan.car.clone();
                Ok(())
            }
            Some(run) => {
                Self::interrupt(run);
                self.pending = Some(plan);
                Ok(())
            }
            None => self.spawn_for(&plan),
        }
    }

    fn stop(&mut self) {
        self.pending = None;
        match self.run.as_mut() {
            Some(run) => Self::interrupt(run),
            None => self.outbox.push(Outside::SessionEnded),
        }
    }

    fn take_screen(&mut self) -> Result<(), String> {
        Err("taking the screen back on demand is not ready yet; the session takes it back when the car's borrow ends".into())
    }

    fn pair_start(&mut self) -> Result<(), String> {
        // The run itself starts, or turns new pairing on, in `reconcile`.
        match self.foreign_run() {
            Some(pid) if self.run.is_none() => {
                Err(format!("a car test is already running (pid {pid}); stop it first"))
            }
            _ => Ok(()),
        }
    }

    fn pair_answer(&mut self, accept: bool) {
        let Some(run) = self.run.as_mut() else { return };
        let Some(device) = run.pending_pair.take() else { return };
        let line = format!("{} {device}", if accept { "accept" } else { "reject" });
        if !Self::control(run, &line) {
            tracing::warn!(line, "could not answer carplay-bluetooth");
        }
    }

    // Turning new pairing off happens in `reconcile`, once the pairing is no longer wanted.
    fn pair_cancel(&mut self) {}

    fn forget(&mut self, car: &Car) {
        if let Some(address) = &car.address {
            let ok = Command::new("bluetoothctl")
                .args(["remove", address])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            tracing::info!(address, ok, "removed the car's pairing");
        }
    }

    fn reconcile(&mut self, want: &Want) {
        // One background run for auto-connect's cars and any pairing, with new pairing on
        // only while a pairing is going on.
        let cars: Vec<(String, String)> = want
            .wait_for
            .iter()
            .filter_map(|p| Some((p.car.clone(), p.address.clone()?)))
            .collect();
        let wanted: BTreeSet<&str> = cars.iter().map(|(_, a)| a.as_str()).collect();
        let pairing = want.pairing.is_some();
        match self.run.as_mut() {
            Some(run) if run.stop_requested => {}
            Some(run) if run.waiting => {
                let have: BTreeSet<&str> = run.cars.iter().map(|(_, a)| a.as_str()).collect();
                let busy = pairing
                    || run.pending_pair.is_some()
                    || run.keep_until.is_some_and(|t| Instant::now() < t);
                if !busy && wanted != have {
                    Self::interrupt(run);
                } else if run.new_on != pairing
                    && Self::control(run, if pairing { "new on" } else { "new off" })
                {
                    run.new_on = pairing;
                }
            }
            Some(run) => {
                if run.new_on && !pairing && Self::control(run, "new off") {
                    run.new_on = false;
                }
            }
            None if (!cars.is_empty() || pairing)
                && self.pending.is_none()
                && self.backoff_until.is_none_or(|t| Instant::now() >= t) =>
            {
                self.backoff_until = None;
                let env = want.wait_for.first().or(want.pairing.as_ref()).map(|p| p.env.clone()).unwrap_or_default();
                if let Err(e) = self.spawn("", cars, &env, true, pairing) {
                    tracing::warn!("auto-connect could not start: {e}");
                    self.backoff_until = Some(Instant::now() + BACKOFF);
                    if pairing {
                        self.outbox.push(Outside::PairingFailed { reason: "other".into() });
                    }
                }
            }
            None => {}
        }
        self.night_sync(&want.night_sync);
        self.stay_awake(want.stay_awake);
    }

    fn poll(&mut self) -> Vec<Outside> {
        self.ticks += 1;
        self.poll_run();
        if self.ticks % 5 == 1 {
            self.poll_uplink();
        }
        std::mem::take(&mut self.outbox)
    }

    fn busy(&self) -> bool {
        self.run.is_some()
    }

    fn car_connected(&mut self, car: &Car) -> Option<bool> {
        let address = car.address.as_ref()?;
        let out = Command::new("bluetoothctl").args(["info", address]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines().find_map(|l| match l.trim() {
            "Connected: yes" => Some(true),
            "Connected: no" => Some(false),
            _ => None,
        })
    }
}

/// `kind key=value key="quoted \"value\""` (carplay-bluetooth's stdout lines).
fn parse_line(line: &str) -> (&str, BTreeMap<String, String>) {
    let (kind, mut rest) = line.split_once(' ').unwrap_or((line, ""));
    let mut fields = BTreeMap::new();
    loop {
        rest = rest.trim_start();
        let Some((key, after)) = rest.split_once('=') else { break };
        let mut value = String::new();
        let end = if let Some(quoted) = after.strip_prefix('"') {
            let mut end = after.len();
            let mut chars = quoted.char_indices();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, e)) = chars.next() {
                            value.push(match e {
                                'n' => '\n',
                                't' => '\t',
                                other => other,
                            });
                        }
                    }
                    '"' => {
                        end = i + 2;
                        break;
                    }
                    c => value.push(c),
                }
            }
            end
        } else {
            let end = after.find(' ').unwrap_or(after.len());
            value.push_str(&after[..end]);
            end
        };
        fields.insert(key.to_string(), value);
        rest = &after[end..];
    }
    (kind, fields)
}

fn newest_run_dir(base: &Path, after: SystemTime) -> Option<PathBuf> {
    let since = after.checked_sub(Duration::from_secs(2)).unwrap_or(after);
    fs::read_dir(base)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let modified = e.metadata().ok()?.modified().ok()?;
            (modified >= since).then(|| (e.file_name(), e.path()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, p)| p)
}

/// The card that talks to the car: `CAR_WIFI`, else the first built-in (PCI) Wi-Fi card, as in
/// car-test.sh.
fn car_card() -> Option<String> {
    if let Ok(card) = std::env::var("CAR_WIFI") {
        return Some(card);
    }
    let mut cards: Vec<String> = fs::read_dir("/sys/class/net")
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| Path::new("/sys/class/net").join(n).join("wireless").exists())
        .collect();
    cards.sort();
    cards.into_iter().find(|n| subsystem(n).as_deref() == Some("pci"))
}

fn subsystem(dev: &str) -> Option<String> {
    let link = fs::read_link(Path::new("/sys/class/net").join(dev).join("device/subsystem")).ok()?;
    Some(link.file_name()?.to_string_lossy().into_owned())
}

fn driver(dev: &str) -> Option<String> {
    let link = fs::read_link(Path::new("/sys/class/net").join(dev).join("device/driver")).ok()?;
    Some(link.file_name()?.to_string_lossy().into_owned())
}

fn nm_connection(dev: &str) -> Option<String> {
    Command::new("nmcli")
        .args(["-g", "GENERAL.CONNECTION", "device", "show", dev])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|n| !n.is_empty() && n != "--")
}

/// What gives the computer internet besides the car card (spec "uplink").
fn uplink(car_card: Option<&str>) -> Value {
    let Ok(out) = Command::new("ip").args(["-j", "route", "show", "default"]).output() else {
        return json!({"kind": "none"});
    };
    let routes: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let mut routes: Vec<(u64, String)> = routes
        .iter()
        .filter_map(|r| Some((r["metric"].as_u64().unwrap_or(0), r["dev"].as_str()?.to_string())))
        // The car card counts only while it is not on the car's network.
        .filter(|(_, dev)| Some(dev.as_str()) != car_card || nm_connection(dev).as_deref() != Some("carscreen-car"))
        .collect();
    routes.sort();
    let Some((_, dev)) = routes.into_iter().next() else { return json!({"kind": "none"}) };
    let connection = || nm_connection(&dev);
    let drv = driver(&dev).unwrap_or_default();
    let (kind, name) = if drv == "ipheth" {
        ("phone_usb", Some("iPhone".to_string()))
    } else if matches!(drv.as_str(), "rndis_host" | "cdc_ncm" | "cdc_ether") {
        ("phone_usb", connection())
    } else if Path::new("/sys/class/net").join(&dev).join("wireless").exists() {
        ("wifi", connection())
    } else if dev.starts_with("en") || dev.starts_with("eth") {
        ("ethernet", connection())
    } else {
        ("other", connection())
    };
    let mut u = BTreeMap::new();
    u.insert("kind", json!(kind));
    u.insert("interface", json!(dev));
    if let Some(name) = name {
        u.insert("name", json!(name));
    }
    json!(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_size_from_the_status_detail() {
        assert_eq!(screen_from_detail("on the car screen, 1060x480")["width"], 1060);
        assert_eq!(screen_from_detail("on the car screen, 1060x480")["height"], 480);
        assert!(screen_from_detail("on the car screen").is_null());
    }

    #[test]
    fn error_codes_from_the_last_step() {
        assert_eq!(error_code("Bluetooth side exited"), "bluetooth");
        assert_eq!(error_code("no Wi-Fi details from the car"), "bluetooth");
        assert_eq!(error_code("joining Peugeot-1234"), "car_wifi");
        assert_eq!(error_code("waiting for the car's CarPlay invite"), "no_receiver");
        assert_eq!(error_code("sender stopped; see x/sender.log"), "stream");
    }

    #[test]
    fn ansi_codes_are_stripped() {
        assert_eq!(strip_ansi("\x1b[32m INFO\x1b[0m screen: resuming"), " INFO screen: resuming");
    }

    #[test]
    fn carplay_bluetooth_lines_parse() {
        let (kind, f) = parse_line(r#"pairing device=02:AA:BB:CC:DD:01 code=482913 name="PEUGEOT \"CAR\" \\ 1""#);
        assert_eq!(kind, "pairing");
        assert_eq!(f["device"], "02:AA:BB:CC:DD:01");
        assert_eq!(f["code"], "482913");
        assert_eq!(f["name"], r#"PEUGEOT "CAR" \ 1"#);
        let (kind, f) = parse_line(
            r#"wifi ssid="Car 1" details="/x/wifi-details.json" channel=149 ipv6= port=7000 homekit_id= car=AA:BB:CC:DD:EE:FF"#,
        );
        assert_eq!(kind, "wifi");
        assert_eq!(f["ssid"], "Car 1");
        assert_eq!(f["ipv6"], "");
        assert_eq!(f["port"], "7000");
        assert_eq!(f["car"], "AA:BB:CC:DD:EE:FF");
        let (kind, f) = parse_line("pairing-failed device=AA:BB:CC:DD:EE:FF reason=timeout");
        assert_eq!((kind, f["reason"].as_str()), ("pairing-failed", "timeout"));
        let (_, f) = parse_line("pairing device=AA:BB:CC:DD:EE:FF code= name=\"\"");
        assert_eq!((f["code"].as_str(), f["name"].as_str()), ("", ""));
    }

    #[test]
    fn car_ids_hide_the_colons() {
        assert_eq!(car_id("02:AA:BB:CC:DD:01"), "car-02aabbccdd01");
    }
}
