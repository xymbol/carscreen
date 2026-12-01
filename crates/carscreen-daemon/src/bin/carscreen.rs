//! `carscreen`: the daemon from the command line, a client of its control socket
//! (libs/control/SPEC.md) like the bar widget. Exits 0 when done, 1 when carscreen refused or
//! failed, 2 when the daemon cannot be reached.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use serde_json::{Value, json};

#[path = "../report.rs"]
mod report;

#[derive(Parser)]
#[command(version, about = "Carscreen from the command line: status, cars, connect, pairing")]
struct Cli {
    /// The daemon's control socket. Default: $XDG_RUNTIME_DIR/carscreen/control.sock.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// The session, cars, pairing, internet and features (the default).
    Status {
        /// The daemon's whole state as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Follow the state: a line each time the session or a pairing changes.
    Watch {
        /// Every state as a JSON line.
        #[arg(long)]
        json: bool,
    },
    /// Start a session with a car now (by name or id; default the most recently seen).
    Connect { car: Option<String> },
    /// End the session, or clear an error.
    Disconnect,
    /// Ask the car for its screen back while it is using it.
    TakeScreen,
    /// Connect to my cars on their own: on or off (prints the setting without one).
    Auto { value: Option<OnOff> },
    /// Pair a new car: shows the code to compare and asks to accept it.
    Pair,
    /// The known cars.
    Cars,
    /// Rename a car here (--reset for the car's own name).
    Rename {
        car: String,
        name: Option<String>,
        #[arg(long, conflicts_with = "name")]
        reset: bool,
    },
    /// Forget a car: its pairing and everything kept for it.
    Forget { car: String },
    /// Change a feature: sound, touch (on, off), location, events (on, off, auto), night_sync.
    Set { feature: String, value: String },
    /// The themes night sync switches between.
    Themes { day: String, night: String },
    /// A summary of a car run to paste into a public issue: no addresses, network names,
    /// positions or identifiers. Default: the newest run folder.
    Report {
        /// A run folder from tools/car-test.sh.
        dir: Option<PathBuf>,
        /// The same as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum OnOff {
    On,
    Off,
}

/// A failure to report and exit with.
struct Fail(u8, String);

type Res<T> = Result<T, Fail>;

fn default_socket() -> PathBuf {
    let run = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        // SAFETY: getuid cannot fail.
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })));
    run.join("carscreen/control.sock")
}

struct Client {
    write: UnixStream,
    read: BufReader<UnixStream>,
    state: Value,
    next_id: u64,
}

impl Client {
    fn connect(path: &PathBuf) -> Res<Client> {
        let s = UnixStream::connect(path).map_err(|e| {
            Fail(2, format!("carscreen is not running ({}: {e}); start it with: systemctl --user start carscreen", path.display()))
        })?;
        let mut c = Client {
            write: s.try_clone().map_err(io)?,
            read: BufReader::new(s),
            state: Value::Null,
            next_id: 0,
        };
        let hello = c.line()?;
        let version = hello["version"].as_str().unwrap_or("");
        if hello["event"] != "hello" || version.split('.').next() != Some("0") {
            return Err(Fail(2, format!("this carscreen speaks control {version:?}; this command needs 0.x")));
        }
        c.request(json!({"cmd": "hello", "client": "carscreen", "role": "user"}))?;
        Ok(c)
    }

    /// The next line from the daemon, keeping the latest state.
    fn line(&mut self) -> Res<Value> {
        let mut text = String::new();
        if self.read.read_line(&mut text).map_err(io)? == 0 {
            return Err(Fail(2, "carscreen closed the connection".into()));
        }
        let v: Value = serde_json::from_str(&text).map_err(|e| Fail(2, format!("not JSON from carscreen: {e}")))?;
        if v["event"] == "state" {
            self.state = v.clone();
        }
        Ok(v)
    }

    /// Sends a request and returns its reply; an error reply becomes a failure.
    fn request(&mut self, mut req: Value) -> Res<Value> {
        self.next_id += 1;
        let id = self.next_id;
        req["id"] = json!(id);
        self.write.write_all(format!("{req}\n").as_bytes()).map_err(io)?;
        loop {
            let v = self.line()?;
            if v["event"] == "reply" && v["id"] == json!(id) {
                if v["ok"] == true {
                    return Ok(v);
                }
                let msg = v["error"]["message"].as_str().unwrap_or("refused").to_string();
                return Err(Fail(1, msg));
            }
        }
    }

    /// The current state (the snapshot from `get_state`).
    fn snapshot(&mut self) -> Res<Value> {
        let reply = self.request(json!({"cmd": "get_state"}))?;
        if reply["state"].is_object() {
            self.state = reply["state"].clone();
        }
        Ok(self.state.clone())
    }

    /// Resolves a car given by id, name (any case) or the start of its name.
    fn car(&mut self, given: Option<&str>) -> Res<Value> {
        let state = self.snapshot()?;
        let cars = state["cars"].as_array().cloned().unwrap_or_default();
        if cars.is_empty() {
            return Err(Fail(1, "no cars yet; pair one with: carscreen pair".into()));
        }
        let Some(given) = given else {
            // Most recently seen first, as the daemon lists them.
            return Ok(cars[0].clone());
        };
        let g = given.to_lowercase();
        let name = |c: &Value| c["name"].as_str().unwrap_or("").to_lowercase();
        if let Some(c) = cars.iter().find(|c| c["id"] == given || name(c) == g) {
            return Ok(c.clone());
        }
        let starts: Vec<&Value> = cars.iter().filter(|c| name(c).starts_with(&g)).collect();
        match starts.as_slice() {
            [one] => Ok((*one).clone()),
            _ => Err(Fail(
                1,
                format!(
                    "no single car matches {given:?}; cars: {}",
                    cars.iter().map(|c| c["name"].as_str().unwrap_or("?")).collect::<Vec<_>>().join(", ")
                ),
            )),
        }
    }
}

fn io(e: std::io::Error) -> Fail {
    Fail(2, format!("talking to carscreen: {e}"))
}

/// Epoch seconds as local "YYYY-MM-DD HH:MM", or "HH:MM" when today.
fn when(t: f64) -> String {
    let fmt = |secs: i64| {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: localtime_r writes into tm; secs is a plain time_t.
        unsafe { libc::localtime_r(&(secs as libc::time_t), &mut tm) };
        (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (y, mo, d, h, mi) = fmt(t as i64);
    let (ny, nmo, nd, _, _) = fmt(now);
    if (y, mo, d) == (ny, nmo, nd) {
        format!("{h:02}:{mi:02}")
    } else {
        format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}")
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// One line for the session, as the widget would say it.
fn session_line(state: &Value) -> String {
    let sess = &state["session"];
    let car = s(&sess["car"]["name"]);
    let with = if car.is_empty() { String::new() } else { format!(" ({car})") };
    let detail = s(&sess["detail"]);
    match s(&sess["state"]) {
        "off" if state["auto_connect"] == true => "no car; waiting for your cars".into(),
        "off" => "no session".into(),
        "found" => format!("found{with}"),
        "connecting" => format!("connecting{with}: {detail}"),
        "on_screen" => {
            let scr = &sess["screen"];
            let size = match (scr["width"].as_u64(), scr["height"].as_u64()) {
                (Some(w), Some(h)) => format!(", {w}x{h}"),
                _ => String::new(),
            };
            format!("on the car screen{with}{size}")
        }
        "borrowed" => format!("the car is using its screen{with}"),
        "stopping" => format!("stopping{with}"),
        "error" => format!("error{with}: {}", s(&sess["error"]["message"])),
        other => format!("{other}{with}: {detail}"),
    }
}

fn pairing_line(p: &Value) -> Option<String> {
    if p.is_null() {
        return None;
    }
    Some(match s(&p["state"]) {
        "discoverable" => "the computer is visible as a phone: add a phone on the car and pick it".into(),
        "confirm" => format!("{} shows code {}: accept or reject", s(&p["car_name"]), s(&p["code"])),
        "finishing" => format!("finishing with {}", s(&p["car_name"])),
        "done" => format!("paired with {}", s(&p["car"]["name"])),
        "failed" => format!("pairing failed: {}", s(&p["reason"])),
        other => other.to_string(),
    })
}

fn uplink_line(u: &Value) -> String {
    let name = s(&u["name"]);
    let iface = s(&u["interface"]);
    let named = match (name.is_empty(), iface.is_empty()) {
        (false, false) => format!(" {name} ({iface})"),
        (false, true) => format!(" {name}"),
        (true, false) => format!(" ({iface})"),
        (true, true) => String::new(),
    };
    match s(&u["kind"]) {
        "none" | "" => "none besides the car's Wi-Fi".into(),
        "phone_usb" => format!("phone over USB{named}"),
        "wifi" => format!("Wi-Fi{named}"),
        "ethernet" => format!("Ethernet{named}"),
        _ => format!("other{named}"),
    }
}

fn print_status(state: &Value) {
    println!("Session:  {}", session_line(state));
    println!("Auto:     {}", if state["auto_connect"] == true { "on" } else { "off" });
    let cars = state["cars"].as_array().cloned().unwrap_or_default();
    if cars.is_empty() {
        println!("Cars:     none yet (carscreen pair)");
    } else {
        for (i, c) in cars.iter().enumerate() {
            let seen = c["last_seen"].as_f64().map(|t| format!(", last seen {}", when(t))).unwrap_or_default();
            println!("{}{}{seen}", if i == 0 { "Cars:     " } else { "          " }, s(&c["name"]));
        }
    }
    if let Some(p) = pairing_line(&state["pairing"]) {
        println!("Pairing:  {p}");
    }
    println!("Internet: {}", uplink_line(&state["uplink"]));
    let mut feats = Vec::new();
    for f in ["sound", "touch", "location", "events", "night_sync"] {
        let v = &state["features"][f];
        let setting = s(&v["setting"]);
        let mut text = format!("{} {setting}", f.replace('_', " "));
        if setting == "auto" {
            text += if v["active"] == true { " (in use)" } else { " (unused)" };
        }
        if v["pending"] == true {
            text += " (next session)";
        }
        feats.push(text);
    }
    println!("Features: {}", feats.join(", "));
}

fn pair(c: &mut Client) -> Res<()> {
    c.request(json!({"cmd": "pair_start"}))?;
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    println!(
        "Pairing. On the car, add a phone and pick \"{}\" (Ctrl-C cancels).",
        hostname.trim()
    );
    // Ctrl-C cancels the pairing on the daemon too.
    let cancel = c.write.try_clone().map_err(io)?;
    let _ = CANCEL.set(cancel);
    // SAFETY: the handler only writes a fixed line to a socket and exits.
    unsafe { libc::signal(libc::SIGINT, on_interrupt as *const () as libc::sighandler_t) };
    let mut asked = String::new();
    loop {
        let p = c.state["pairing"].clone();
        match s(&p["state"]) {
            "confirm" if asked != s(&p["code"]) => {
                asked = s(&p["code"]).to_string();
                let code = if asked.is_empty() { "no code".to_string() } else { format!("code {asked}") };
                print!("{} asks to pair, {code}. Does the car show the same? [y/N] ", s(&p["car_name"]));
                std::io::stdout().flush().ok();
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer).ok();
                let yes = matches!(answer.trim(), "y" | "Y" | "yes");
                c.request(json!({"cmd": if yes { "pair_accept" } else { "pair_reject" }}))?;
                if yes {
                    println!("Accepted; finishing the pairing.");
                }
            }
            "done" => {
                println!("Paired with {}.", s(&p["car"]["name"]));
                return Ok(());
            }
            "failed" => {
                let why = match s(&p["reason"]) {
                    "timeout" => "nothing came from the car in time",
                    "rejected" => "rejected",
                    "cancelled" => "cancelled",
                    _ => "something went wrong; see journalctl --user -u carscreen",
                };
                return Err(Fail(1, format!("pairing failed: {why}")));
            }
            "" if !asked.is_empty() => return Ok(()),
            _ => {}
        }
        c.line()?;
    }
}

static CANCEL: std::sync::OnceLock<UnixStream> = std::sync::OnceLock::new();

extern "C" fn on_interrupt(_: libc::c_int) {
    if let Some(mut s) = CANCEL.get() {
        let _ = s.write_all(b"{\"cmd\":\"pair_cancel\"}\n");
    }
    // SAFETY: _exit is async-signal-safe.
    unsafe { libc::_exit(130) };
}

fn watch(c: &mut Client, json_out: bool) -> Res<()> {
    let mut last = String::new();
    let mut print = |state: &Value| {
        if json_out {
            println!("{state}");
            return;
        }
        let mut line = session_line(state);
        if let Some(p) = pairing_line(&state["pairing"]) {
            line += &format!("; pairing: {p}");
        }
        if line != last {
            let t = state["t"].as_f64().map(when).unwrap_or_default();
            println!("{t}  {line}");
            last = line;
        }
    };
    let state = c.snapshot()?;
    print(&state);
    loop {
        let v = c.line()?;
        if v["event"] == "state" {
            print(&v);
        }
        std::io::stdout().flush().ok();
    }
}

fn print_report(dir: Option<PathBuf>, json_out: bool) -> Res<()> {
    let dir = match dir.or_else(report::newest_run) {
        Some(d) => d,
        None => return Err(Fail(1, "no run folder found in ~/.local/state/carscreen/car-test; give one".into())),
    };
    if !dir.is_dir() {
        return Err(Fail(1, format!("{} is not a folder", dir.display())));
    }
    eprintln!("carscreen: report from {}", dir.display());
    let r = report::build(&dir, true);
    if json_out {
        println!("{}", report::json(&r));
    } else {
        print!("{}", report::markdown(&r));
    }
    Ok(())
}

fn run(cli: Cli) -> Res<()> {
    if let Some(Cmd::Report { dir, json }) = cli.command {
        return print_report(dir, json);
    }
    let path = cli.socket.unwrap_or_else(default_socket);
    let mut c = Client::connect(&path)?;
    match cli.command.unwrap_or(Cmd::Status { json: false }) {
        Cmd::Status { json } => {
            let state = c.snapshot()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&state).unwrap_or_default());
            } else {
                print_status(&state);
            }
        }
        Cmd::Watch { json } => watch(&mut c, json)?,
        Cmd::Connect { car } => {
            let car = c.car(car.as_deref())?;
            c.request(json!({"cmd": "connect", "car": car["id"]}))?;
            println!("Connecting to {}.", s(&car["name"]));
        }
        Cmd::Disconnect => {
            c.request(json!({"cmd": "disconnect"}))?;
        }
        Cmd::TakeScreen => {
            c.request(json!({"cmd": "take_screen"}))?;
        }
        Cmd::Auto { value: None } => {
            let state = c.snapshot()?;
            println!("{}", if state["auto_connect"] == true { "on" } else { "off" });
        }
        Cmd::Auto { value: Some(v) } => {
            c.request(json!({"cmd": "set_auto_connect", "on": matches!(v, OnOff::On)}))?;
        }
        Cmd::Pair => pair(&mut c)?,
        Cmd::Cars => {
            let state = c.snapshot()?;
            for car in state["cars"].as_array().cloned().unwrap_or_default() {
                let seen = car["last_seen"].as_f64().map(when).unwrap_or_else(|| "never".into());
                println!("{}\t{}\tlast seen {seen}", s(&car["name"]), s(&car["id"]));
            }
        }
        Cmd::Rename { car, name, reset } => {
            let car = c.car(Some(&car))?;
            let name = if reset {
                Value::Null
            } else {
                json!(name.ok_or_else(|| Fail(1, "give a name, or --reset".into()))?)
            };
            c.request(json!({"cmd": "rename_car", "car": car["id"], "name": name}))?;
        }
        Cmd::Forget { car } => {
            let car = c.car(Some(&car))?;
            c.request(json!({"cmd": "forget_car", "car": car["id"]}))?;
            println!("Forgot {}.", s(&car["name"]));
        }
        Cmd::Set { feature, value } => {
            c.request(json!({"cmd": "set_feature", "feature": feature.replace('-', "_"), "value": value}))?;
        }
        Cmd::Themes { day, night } => {
            c.request(json!({"cmd": "set_themes", "day": day, "night": night}))?;
        }
        Cmd::Report { .. } => unreachable!("handled before connecting"),
    }
    Ok(())
}

fn main() -> ExitCode {
    // A closed pipe (carscreen watch | head) ends quietly.
    // SAFETY: restoring the default action for SIGPIPE.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail(code, msg)) => {
            eprintln!("carscreen: {msg}");
            ExitCode::from(code)
        }
    }
}
