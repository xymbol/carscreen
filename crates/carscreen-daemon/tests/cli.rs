//! The `carscreen` command against the daemon in `--simulate` mode, which takes the car's side
//! as JSON lines on stdin.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

struct Sim {
    child: Child,
    stdin: ChildStdin,
    dir: PathBuf,
    socket: PathBuf,
}

impl Sim {
    fn start(name: &str, given: &str) -> Sim {
        let dir = std::env::temp_dir().join(format!("carscreen-cli-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("control.sock");
        let mut child = Command::new(env!("CARGO_BIN_EXE_carscreen-daemon"))
            .args(["--simulate", "--socket", socket.to_str().unwrap(), "--given", given])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "ready");
        let stdin = child.stdin.take().unwrap();
        Sim { child, stdin, dir, socket }
    }

    /// Something the car does.
    fn car(&mut self, event: &str) {
        writeln!(self.stdin, "{event}").unwrap();
    }

    fn cli(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_carscreen"));
        c.arg("--socket").arg(&self.socket).args(args);
        c
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = self.cli(args).output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for Sim {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const TWO_CARS: &str = r#"{"auto_connect": true, "cars": [
  {"id": "c1", "name": "Peugeot", "protocols": ["carplay"], "last_seen": 1796000000},
  {"id": "c2", "name": "Toyota", "protocols": ["carplay"], "last_seen": null}],
  "uplink": {"kind": "wifi", "interface": "wlan1", "name": "Home"}}"#;

/// The pairing command's stdout, a chunk at a time, until `text` shows up.
fn read_until(rx: &mpsc::Receiver<String>, seen: &mut String, text: &str) {
    while !seen.contains(text) {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(chunk) => seen.push_str(&chunk),
            Err(_) => panic!("no {text:?} in: {seen}"),
        }
    }
}

/// Starts `carscreen pair`, with its stdout read chunk by chunk (the question has no newline).
fn start_pair(sim: &Sim) -> (Child, ChildStdin, mpsc::Receiver<String>) {
    let mut child = sim.cli(&["pair"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = [0u8; 512];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                break;
            }
        }
    });
    (child, stdin, rx)
}

#[test]
fn status_cars_and_settings() {
    let sim = Sim::start("status", TWO_CARS);
    let (code, out, _) = sim.run(&[]);
    assert_eq!(code, 0);
    assert!(out.contains("Session:  no car; waiting for your cars"), "{out}");
    assert!(out.contains("Wi-Fi Home (wlan1)"), "{out}");
    assert!(out.contains("location auto (unused)"), "{out}");
    let (_, out, _) = sim.run(&["cars"]);
    assert_eq!(out.lines().count(), 2);
    assert!(out.starts_with("Peugeot\tc1\t"), "{out}");
    let (code, _, _) = sim.run(&["auto", "off"]);
    assert_eq!(code, 0);
    assert_eq!(sim.run(&["auto"]).1.trim(), "off");
    let (code, _, err) = sim.run(&["set", "sound", "loud"]);
    assert_eq!(code, 1);
    assert!(err.contains("does not take"), "{err}");
    let (code, out, _) = sim.run(&["status", "--json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["auto_connect"], false);
}

#[test]
fn connect_picks_a_car_by_the_start_of_its_name() {
    let sim = Sim::start("connect", TWO_CARS);
    let (code, out, _) = sim.run(&["connect", "toy"]);
    assert_eq!((code, out.trim()), (0, "Connecting to Toyota."));
    assert!(sim.run(&[]).1.contains("connecting (Toyota)"));
    let (code, _, err) = sim.run(&["connect"]);
    assert_eq!(code, 1, "{err}");
    assert_eq!(sim.run(&["disconnect"]).0, 0);
    let (code, _, err) = sim.run(&["forget", "volvo"]);
    assert_eq!(code, 1);
    assert!(err.contains("Peugeot") && err.contains("Toyota"), "{err}");
}

#[test]
fn pairing_shows_the_code_and_accepts_it() {
    let mut sim = Sim::start("pair", r#"{"cars": []}"#);
    let (mut child, mut stdin, rx) = start_pair(&sim);
    let mut seen = String::new();
    read_until(&rx, &mut seen, "Pairing.");
    sim.car(r#"{"pairing_code": {"code": "482913", "car_name": "Peugeot"}}"#);
    read_until(&rx, &mut seen, "Peugeot asks to pair, code 482913. Does the car show the same? [y/N]");
    writeln!(stdin, "y").unwrap();
    read_until(&rx, &mut seen, "Accepted");
    sim.car(r#"{"paired": {"car": {"id": "c1", "name": "Peugeot", "protocols": ["carplay"]}}}"#);
    read_until(&rx, &mut seen, "Paired with Peugeot.");
    assert!(child.wait().unwrap().success());
    assert!(sim.run(&["cars"]).1.starts_with("Peugeot\tc1"));
}

#[test]
fn pairing_rejected_exits_1() {
    let mut sim = Sim::start("pair-no", r#"{"cars": []}"#);
    let (child, mut stdin, rx) = start_pair(&sim);
    let mut seen = String::new();
    read_until(&rx, &mut seen, "Pairing.");
    sim.car(r#"{"pairing_code": {"code": "111111", "car_name": "Toyota"}}"#);
    read_until(&rx, &mut seen, "[y/N]");
    writeln!(stdin, "n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("pairing failed: rejected"));
}

#[test]
fn no_daemon_exits_2() {
    let out = Command::new(env!("CARGO_BIN_EXE_carscreen"))
        .args(["--socket", "/nonexistent/control.sock"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("systemctl --user start carscreen"));
}
