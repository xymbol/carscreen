//! Advertises the phone's CarPlay control service and answers the head unit's invite
//! (libs/session "Before the session: the control invite"). Writes the inviting car's address
//! to `--invite-file` on its `GET /ctrl-int/1/connect`.

use std::path::PathBuf;

use clap::Parser;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(version, about = "Advertise the CarPlay control service and answer the car's invite")]
struct Cli {
    /// The phone's (this computer's) Bluetooth address.
    #[arg(long)]
    id: String,
    #[arg(long, default_value_t = carplay_sender::ctrl::DEFAULT_PORT)]
    port: u16,
    /// Where the inviting car's address is written.
    #[arg(long)]
    invite_file: Option<PathBuf>,
    /// How long to advertise.
    #[arg(long, default_value_t = 600.0)]
    seconds: f64,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    carplay_sender::ctrl::run(carplay_sender::ctrl::Options {
        id: cli.id,
        port: cli.port,
        invite_file: cli.invite_file,
        seconds: cli.seconds,
    })
    .await
}
