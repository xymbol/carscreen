use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

/// Streams a video command's H.264 to a CarPlay head unit over IP and
/// receives its touches.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// The head unit's AirPlay receiver, as HOST:PORT.
    #[arg(long)]
    receiver: String,
    /// A shell command that prints Annex B H.264 to stdout, at the display's
    /// size, with an access unit delimiter before each access unit. `{width}`
    /// and `{height}` are replaced with the size the head unit reports.
    #[arg(long)]
    video_cmd: String,
    /// Deliver touches through a uinput device named carscreen-touch
    /// instead of only logging them.
    #[arg(long)]
    uinput: bool,
    /// Take the main screen after RECORD (priority 500) instead of waiting
    /// for the head unit to hand it over.
    #[arg(long)]
    take_screen: bool,
    /// A shell command that prints raw PCM, S16LE 48 kHz stereo, to stdout.
    /// With it the sender takes main audio and streams it to the head unit;
    /// without it there is no audio stream.
    #[arg(long, value_name = "COMMAND")]
    audio_cmd: Option<String>,
    /// Do not run the iAP2 tunnel over iAPSendMessage and do not send
    /// disableBluetooth; the head unit's tunnel bytes are only logged.
    #[arg(long)]
    no_tunnel: bool,
    /// iAP2 message order over the tunnel: auth-first or identification-first.
    #[arg(long, value_name = "ORDER", default_value = "auth-first")]
    tunnel_order: carplay_sender::Order,
    /// Send video config frames with flags 0x0114 (no "respect timestamps")
    /// instead of 0x0116. Also set by CARPLAY_CONFIG_FLAGS_0114.
    #[arg(long)]
    no_frame_timestamps: bool,
    /// Where the sender's identity and paired receivers are kept.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// deviceID sent in initial setup (head units expect the phone's Bluetooth address).
    #[arg(long)]
    device_id: Option<String>,
    /// macAddress sent in initial setup (the phone's Wi-Fi MAC).
    #[arg(long)]
    mac_address: Option<String>,
    /// Append per-second video stats to this file, one JSON object per line.
    #[arg(long, value_name = "FILE")]
    stats_file: Option<PathBuf>,
    /// Serve car and session events to apps on this Unix socket (libs/events).
    /// CARSCREEN_EVENTS=1 uses $XDG_RUNTIME_DIR/carscreen/events.sock.
    #[arg(long, value_name = "PATH")]
    events_socket: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let cli = Cli::parse();
    let state_dir = match cli.state_dir {
        Some(dir) => dir,
        None => carplay_sender::default_state_dir()?,
    };
    carplay_sender::run(carplay_sender::Options {
        receiver: cli.receiver,
        video_cmd: cli.video_cmd,
        uinput: cli.uinput,
        take_screen: cli.take_screen,
        audio_cmd: cli.audio_cmd,
        tunnel: !cli.no_tunnel,
        tunnel_order: cli.tunnel_order,
        config_flags: if cli.no_frame_timestamps
            || std::env::var_os("CARPLAY_CONFIG_FLAGS_0114").is_some()
        {
            carplay_sender::video::CONFIG_FLAGS_NO_TIMESTAMPS
        } else {
            carplay_sender::video::CONFIG_FLAGS
        },
        state_dir,
        device_id: cli.device_id,
        mac_address: cli.mac_address,
        stats_file: cli.stats_file,
        events_socket: cli.events_socket.or_else(|| {
            std::env::var_os("CARSCREEN_EVENTS")
                .is_some_and(|v| v == "1")
                .then(carplay_sender::app_events::default_path)
        }),
    })
    .await
}
