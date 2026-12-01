//! The real backend end to end, with tests/fake-repo/tools/car-test.sh standing in for the
//! car: the daemon runs in a temporary HOME, state and runtime directory, so nothing of the
//! user's (Stay Awake, daemon.json, the control socket) is touched.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Daemon {
    child: Child,
    dir: PathBuf,
    socket: PathBuf,
}

impl Daemon {
    fn start(name: &str, car_env: Value, auto_connect: bool) -> Daemon {
        let store = json!({
            "auto_connect": auto_connect,
            "cars": [{"id": "car-1", "name": "Test car", "own_name": "Test car",
                      "address": "00:11:22:33:44:55", "env": car_env}],
        });
        Daemon::start_with(name, store, &[])
    }

    /// A daemon with this `daemon.json` and extra environment (inherited by the fake run).
    fn start_with(name: &str, store: Value, env: &[(&str, &str)]) -> Daemon {
        let dir = std::env::temp_dir().join(format!("carscreen-daemon-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = dir.join("state/carscreen");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::write(state.join("daemon.json"), store.to_string()).unwrap();
        let socket = dir.join("run/control.sock");
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-repo");
        let child = Command::new(env!("CARGO_BIN_EXE_carscreen-daemon"))
            .args(["--socket", socket.to_str().unwrap(), "--repo", repo.to_str().unwrap()])
            .env("HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("CAR_WIFI", "none-for-tests")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "the daemon did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        Daemon { child, dir, socket }
    }

    fn stop(mut self) -> std::process::ExitStatus {
        // SAFETY: plain kill(2) on our own child.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        self.child.wait().unwrap()
    }

    fn runs(&self) -> usize {
        std::fs::read_dir(self.dir.join("state/carscreen/car-test")).map_or(0, |d| d.count())
    }

    /// Waits until the run's file has `text`, or panics.
    fn wait_file(&self, file: &str, text: &str, secs: u64) -> String {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let got = std::fs::read_to_string(self.run_dir().join(file)).unwrap_or_default();
            if got.contains(text) {
                return got;
            }
            assert!(Instant::now() < deadline, "{file} has no {text:?} within {secs} s: {got:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The last fake run's folder.
    fn run_dir(&self) -> PathBuf {
        let mut runs: Vec<PathBuf> = std::fs::read_dir(self.dir.join("state/carscreen/car-test"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        runs.sort();
        runs.pop().unwrap()
    }
}

/// A failing test still stops the daemon (which stops its fake run) and removes its files.
impl Drop for Daemon {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            // SAFETY: plain kill(2) on our own child.
            unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Client {
    write: UnixStream,
    read: BufReader<UnixStream>,
    last: Value,
}

impl Client {
    fn new(d: &Daemon) -> Client {
        let s = UnixStream::connect(&d.socket).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let mut c = Client { write: s.try_clone().unwrap(), read: BufReader::new(s), last: Value::Null };
        c.send(json!({"cmd": "hello", "client": "test", "role": "user"}));
        c
    }

    fn send(&mut self, v: Value) {
        self.write.write_all(format!("{v}\n").as_bytes()).unwrap();
    }

    /// Reads until a `state` matches, or panics after `secs` with the last state seen.
    fn wait(&mut self, secs: u64, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(secs);
        if self.last.is_object() && pred(&self.last) {
            return self.last.clone();
        }
        while Instant::now() < deadline {
            let mut line = String::new();
            match self.read.read_line(&mut line) {
                Ok(n) if n > 0 => {
                    let v: Value = serde_json::from_str(&line).unwrap();
                    if v["event"] == "state" {
                        self.last = v.clone();
                        if pred(&v) {
                            return v;
                        }
                    }
                }
                _ => {}
            }
        }
        panic!("no state with {what} within {secs} s; last: {}", self.last);
    }

    fn reply(&mut self, cmd: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let mut line = String::new();
            if let Ok(n) = self.read.read_line(&mut line) {
                if n == 0 {
                    break;
                }
                let v: Value = serde_json::from_str(&line).unwrap();
                if v["event"] == "state" {
                    self.last = v.clone();
                } else if v["event"] == "reply" && v["cmd"] == cmd {
                    return v;
                }
            }
        }
        panic!("no reply to {cmd}");
    }
}

fn session(s: &Value) -> &str {
    s["session"]["state"].as_str().unwrap_or("")
}

#[test]
fn connect_borrow_and_disconnect() {
    let d = Daemon::start("connect", json!({"FAKE_BORROW": "1"}), false);
    let mut c = Client::new(&d);
    c.send(json!({"cmd": "connect", "car": "car-1"}));
    assert_eq!(c.reply("connect")["ok"], true);
    let s = c.wait(3, "connecting", |s| session(s) == "connecting");
    assert_eq!(s["session"]["car"]["name"], "Test car");
    c.wait(5, "a detail from car-test", |s| s["session"]["detail"] == "joining Car-1234");
    let s = c.wait(10, "on_screen", |s| session(s) == "on_screen");
    assert_eq!(s["session"]["screen"]["width"], 1060);
    assert_eq!(s["session"]["protocol"], "carplay");
    // The session keeps the computer awake.
    assert!(d.dir.join(".local/state/omarchy/indicators/stay-awake").exists());
    c.wait(5, "borrowed", |s| session(s) == "borrowed");
    c.wait(5, "on_screen again", |s| session(s) == "on_screen");
    // The features reach the run as environment.
    let env = std::fs::read_to_string(d.run_dir().join("env")).unwrap();
    for line in ["AUDIO=1", "TOUCH=1", "CARPLAY_LOCATION=1", "CARSCREEN_EVENTS=1", "NO_UPLINK=1", "STAY_AWAKE=0"] {
        assert!(env.lines().any(|l| l == line), "{line} missing from {env}");
    }
    c.send(json!({"cmd": "disconnect"}));
    c.wait(3, "stopping", |s| session(s) == "stopping");
    let s = c.wait(5, "off", |s| session(s) == "off");
    assert!(s["cars"][0]["last_seen"].is_number());
    assert!(!d.dir.join(".local/state/omarchy/indicators/stay-awake").exists());
    assert!(d.stop().success());
}

#[test]
fn a_failed_run_is_an_error_with_its_step() {
    let d = Daemon::start("fail", json!({"FAKE_FAIL": "1"}), false);
    let mut c = Client::new(&d);
    c.send(json!({"cmd": "connect", "car": "car-1"}));
    let s = c.wait(10, "error", |s| session(s) == "error");
    assert_eq!(s["session"]["error"]["code"], "car_wifi");
    c.send(json!({"cmd": "disconnect"}));
    c.wait(3, "off after clearing", |s| session(s) == "off");
    assert!(d.stop().success());
}

#[test]
fn auto_connect_waits_quietly_then_connects() {
    let d = Daemon::start("auto", json!({"FAKE_WAIT": "3"}), false);
    let mut c = Client::new(&d);
    c.send(json!({"cmd": "set_auto_connect", "on": true}));
    // While the run waits for the car, the session stays off.
    std::thread::sleep(Duration::from_secs(2));
    let s = c.wait(1, "auto_connect on", |s| s["auto_connect"] == true);
    assert_eq!(session(&s), "off");
    let s = c.wait(8, "connecting on its own", |s| session(s) == "connecting");
    assert_eq!(s["session"]["car"]["id"], "car-1");
    c.wait(10, "on_screen", |s| session(s) == "on_screen");
    // Disconnect leaves the car alone: no new waiting run starts.
    c.send(json!({"cmd": "disconnect"}));
    c.wait(5, "off", |s| session(s) == "off");
    std::thread::sleep(Duration::from_secs(2));
    let runs = std::fs::read_dir(d.dir.join("state/carscreen/car-test")).unwrap().count();
    assert_eq!(runs, 1, "a new run started after disconnect");
    assert!(d.stop().success());
}

#[test]
fn turning_auto_connect_off_ends_the_waiting_run() {
    let d = Daemon::start("auto-off", json!({"FAKE_WAIT": "30"}), true);
    let mut c = Client::new(&d);
    std::thread::sleep(Duration::from_secs(2));
    assert!(d.run_dir().join("args").exists(), "no waiting run");
    c.send(json!({"cmd": "set_auto_connect", "on": false}));
    c.wait(2, "auto_connect off", |s| s["auto_connect"] == false);
    std::thread::sleep(Duration::from_secs(2));
    let s = c.wait(1, "still off", |s| session(s) == "off");
    assert_eq!(s["session"]["error"], Value::Null);
    let status = std::fs::read_to_string(d.dir.join("state/carscreen/status.json")).unwrap();
    assert!(status.contains("\"off\""), "the fake run was not stopped: {status}");
    assert!(d.stop().success());
}

fn pairing(s: &Value) -> &str {
    s["pairing"]["state"].as_str().unwrap_or("")
}

#[test]
fn pairing_a_new_car_from_the_widget() {
    let d = Daemon::start_with(
        "pair",
        json!({"auto_connect": false, "cars": []}),
        &[("FAKE_PAIR", "AA:BB:CC:DD:EE:01")],
    );
    let mut c = Client::new(&d);
    c.send(json!({"cmd": "pair_start"}));
    assert_eq!(c.reply("pair_start")["ok"], true);
    c.wait(2, "discoverable", |s| pairing(s) == "discoverable");
    let s = c.wait(8, "the code to confirm", |s| pairing(s) == "confirm");
    assert_eq!(s["pairing"]["code"], "482913");
    assert_eq!(s["pairing"]["car_name"], "New car");
    // A run only for a new car.
    assert_eq!(std::fs::read_to_string(d.run_dir().join("args")).unwrap().trim(), "start new 43200");
    assert!(std::fs::read_to_string(d.run_dir().join("env")).unwrap().contains("PAIR_NEW=1"));
    c.send(json!({"cmd": "pair_accept"}));
    c.wait(2, "finishing", |s| pairing(s) == "finishing");
    let s = c.wait(5, "done", |s| pairing(s) == "done");
    assert_eq!(s["pairing"]["car"]["id"], "car-aabbccddee01");
    assert_eq!(s["cars"][0]["name"], "New car");
    d.wait_file("control.log", "accept AA:BB:CC:DD:EE:01", 2);
    // The same run goes on with the new car, auto-connect off.
    let s = c.wait(8, "connecting with the new car", |s| session(s) == "connecting");
    assert_eq!(s["session"]["car"]["id"], "car-aabbccddee01");
    c.wait(10, "on_screen", |s| session(s) == "on_screen");
    assert_eq!(d.runs(), 1);
    c.send(json!({"cmd": "disconnect"}));
    c.wait(5, "off", |s| session(s) == "off");
    assert!(d.stop().success());
}

#[test]
fn pairing_rides_on_the_waiting_run_and_can_be_cancelled() {
    let d = Daemon::start_with(
        "pair-wait",
        json!({"auto_connect": true, "cars": [{"id": "car-1", "name": "Test car", "own_name": "Test car",
               "address": "00:11:22:33:44:55", "env": {"FAKE_WAIT": "60"}}]}),
        &[("FAKE_PAIR", "AA:BB:CC:DD:EE:02")],
    );
    let mut c = Client::new(&d);
    std::thread::sleep(Duration::from_secs(2));
    assert!(std::fs::read_to_string(d.run_dir().join("env")).unwrap().contains("PAIR_NEW=0"));
    c.send(json!({"cmd": "pair_start"}));
    assert_eq!(c.reply("pair_start")["ok"], true);
    let s = c.wait(5, "the code to confirm", |s| pairing(s) == "confirm");
    assert_eq!(s["pairing"]["car_name"], "New car");
    d.wait_file("control.log", "new on", 1);
    c.send(json!({"cmd": "pair_cancel"}));
    let s = c.wait(2, "cancelled", |s| pairing(s) == "failed");
    assert_eq!(s["pairing"]["reason"], "cancelled");
    d.wait_file("control.log", "new off", 3);
    // The pairing never restarted the waiting run, and the session stayed off.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(d.runs(), 1);
    let s = c.wait(1, "still off", |s| session(s) == "off");
    assert_eq!(s["cars"].as_array().unwrap().len(), 1);
    assert!(d.stop().success());
}

#[test]
fn auto_connect_waits_for_every_car() {
    let d = Daemon::start_with(
        "two-cars",
        json!({"auto_connect": true, "cars": [
            {"id": "car-1", "name": "Test car", "own_name": "Test car", "address": "00:11:22:33:44:55",
             "last_seen": 200.0, "env": {"FAKE_WAIT": "2", "FAKE_CAR": "00:11:22:33:44:66"}},
            {"id": "car-2", "name": "Second car", "own_name": "Second car", "address": "00:11:22:33:44:66",
             "last_seen": 100.0, "env": {}},
        ]}),
        &[],
    );
    let mut c = Client::new(&d);
    let s = c.wait(10, "connecting with the second car", |s| session(s) == "connecting");
    assert_eq!(s["session"]["car"]["name"], "Second car");
    assert_eq!(
        std::fs::read_to_string(d.run_dir().join("args")).unwrap().trim(),
        "start 00:11:22:33:44:55,00:11:22:33:44:66 43200"
    );
    c.wait(10, "on_screen", |s| session(s) == "on_screen");
    c.send(json!({"cmd": "disconnect"}));
    c.wait(5, "off", |s| session(s) == "off");
    assert!(d.stop().success());
}
