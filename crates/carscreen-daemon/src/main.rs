//! carscreen's daemon: serves the control socket (libs/control/SPEC.md) and runs the car
//! sessions behind it. Run as a systemd user service; `--simulate` takes what would come from
//! the car as JSON lines on stdin instead, for `tools/control-test.py`.

mod core;
mod real;

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Parser;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;

use crate::core::{BACKLOG, Backend, Core, NoBackend, Outside, Store, Timer};

#[derive(Parser)]
#[command(about = "carscreen's daemon: the control socket and the car sessions behind it")]
struct Cli {
    /// Default: $XDG_RUNTIME_DIR/carscreen/control.sock.
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Drive nothing: what the car does comes as JSON lines on stdin (tests.yaml `daemon`
    /// steps). Prints "ready" on stdout once listening. Keeps no state.
    #[arg(long)]
    simulate: bool,
    /// Starting state, a partial `state` as JSON (with --simulate).
    #[arg(long, default_value = "{}")]
    given: String,
    /// Where cars and settings are kept. Default: $XDG_STATE_HOME/carscreen/daemon.json.
    #[arg(long)]
    state_file: Option<PathBuf>,
    /// The carscreen checkout with tools/car-test.sh. Default: the one this was built from.
    #[arg(long)]
    repo: Option<PathBuf>,
}

enum Input {
    Connected(u64, mpsc::Sender<String>),
    Line(u64, String),
    Closed(u64),
    Sim(Value),
    Tick,
    Timer(Timer),
    Shutdown,
}

fn default_socket() -> PathBuf {
    let run = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        // SAFETY: getuid cannot fail.
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })));
    run.join("carscreen/control.sock")
}

/// Takes the socket path: removes a stale socket file, refuses if a daemon is listening.
fn claim(path: &Path) -> anyhow::Result<UnixListener> {
    if let Some(dir) = path.parent()
        && !dir.exists() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            bail!("another carscreen daemon is listening on {}", path.display());
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn load_store(path: &Path) -> Store {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("{} is not readable ({e}); starting afresh", path.display());
            Store::default()
        }),
        Err(_) => Store::default(),
    }
}

fn save_store(path: &Path, store: &Store) {
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(store).unwrap_or_default() + "\n";
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)) {
        tracing::warn!("could not save {}: {e}", path.display());
    }
}

async fn serve_conn(id: u64, stream: UnixStream, inputs: mpsc::UnboundedSender<Input>) {
    let (read, mut write) = stream.into_split();
    let (tx, mut rx) = mpsc::channel::<String>(BACKLOG);
    let _ = inputs.send(Input::Connected(id, tx));
    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if write.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                break;
            }
        }
        // The core dropped us (closed, or too far behind): end the connection.
        let _ = write.shutdown().await;
    });
    let mut lines = BufReader::new(read).lines();
    loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    if !line.trim().is_empty() {
                        let _ = inputs.send(Input::Line(id, line));
                    }
                }
                _ => break,
            },
            _ = writer_done(&writer) => break,
        }
    }
    let _ = inputs.send(Input::Closed(id));
    writer.abort();
}

async fn writer_done(writer: &tokio::task::JoinHandle<()>) {
    while !writer.is_finished() {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let socket = cli.socket.clone().unwrap_or_else(default_socket);

    let (inputs, mut input_rx) = mpsc::unbounded_channel::<Input>();
    let (timer_tx, mut timer_rx) = mpsc::unbounded_channel::<(f64, Timer)>();

    let state_file = (!cli.simulate)
        .then(|| cli.state_file.clone().unwrap_or_else(|| real::state_dir().join("daemon.json")));
    let (store, backend): (Store, Box<dyn Backend>) = if cli.simulate {
        let given: Value = serde_json::from_str(&cli.given).context("--given is not JSON")?;
        (Store::from_given(&given), Box::new(NoBackend))
    } else {
        let mut store = load_store(state_file.as_ref().unwrap());
        if real::import_cars(&mut store) {
            save_store(state_file.as_ref().unwrap(), &store);
        }
        let repo = cli
            .repo
            .clone()
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
        let repo = repo.canonicalize().with_context(|| format!("repo {}", repo.display()))?;
        tracing::info!(repo = %repo.display(), "running car sessions through tools/car-test.sh");
        (store, Box::new(real::Real::new(repo)))
    };
    let given_uplink = cli.simulate.then(|| serde_json::from_str::<Value>(&cli.given).ok()).flatten();
    let mut core = Core::new(store, backend, timer_tx);
    if let Some(uplink) = given_uplink.as_ref().map(|g| g["uplink"].clone()).filter(|u| u.is_object()) {
        core.set_uplink(uplink);
    }

    let listener = claim(&socket)?;
    tracing::info!(socket = %socket.display(), "listening");

    // Connections.
    let accept_inputs = inputs.clone();
    tokio::spawn(async move {
        let mut next = 0u64;
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    next += 1;
                    tokio::spawn(serve_conn(next, stream, accept_inputs.clone()));
                }
                Err(e) => tracing::warn!("accept: {e}"),
            }
        }
    });

    // Timers the core sets.
    let timer_inputs = inputs.clone();
    tokio::spawn(async move {
        while let Some((seconds, timer)) = timer_rx.recv().await {
            let inputs = timer_inputs.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs_f64(seconds)).await;
                let _ = inputs.send(Input::Timer(timer));
            });
        }
    });

    if cli.simulate {
        // The car's side, from stdin.
        let sim_inputs = inputs.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(tokio::io::stdin()).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                match serde_json::from_str::<Value>(&line) {
                    Ok(v) => {
                        let _ = sim_inputs.send(Input::Sim(v));
                    }
                    Err(_) if line.trim().is_empty() => {}
                    Err(e) => tracing::warn!("not JSON on stdin: {e}"),
                }
            }
        });
        println!("ready");
    } else {
        let tick_inputs = inputs.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(1));
            loop {
                every.tick().await;
                if tick_inputs.send(Input::Tick).is_err() {
                    break;
                }
            }
        });
    }

    // Signals.
    let signal_inputs = inputs.clone();
    tokio::spawn(async move {
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        let mut int = signal(SignalKind::interrupt()).expect("SIGINT handler");
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
        let _ = signal_inputs.send(Input::Shutdown);
    });

    let mut stopping = false;
    let mut deadline = None;
    while let Some(input) = input_rx.recv().await {
        match input {
            Input::Connected(id, tx) => core.connect(id, tx),
            Input::Line(id, line) => core.request(id, &line),
            Input::Closed(id) => core.close(id),
            Input::Sim(v) => {
                for event in Outside::from_sim(&v) {
                    core.outside(event);
                }
            }
            Input::Tick => core.tick(),
            Input::Timer(t) => core.timer(t),
            Input::Shutdown => {
                if !stopping {
                    tracing::info!("shutting down; undoing any session first");
                    stopping = true;
                    core.shutdown();
                    deadline = Some(tokio::time::Instant::now() + Duration::from_secs(140));
                }
            }
        }
        if let Some(path) = &state_file
            && core.store_dirty {
                core.store_dirty = false;
                save_store(path, &core.store);
            }
        if stopping && (!core.busy() || deadline.is_some_and(|d| tokio::time::Instant::now() >= d)) {
            break;
        }
    }
    let _ = std::fs::remove_file(&socket);
    tracing::info!("stopped");
    Ok(())
}
