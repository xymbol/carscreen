use anyhow::Context;
use std::path::PathBuf;

use carplay_bluetooth::cars::{Cars, Mac};
use carplay_bluetooth::{Order, bluez, order, sdp};
use clap::{Parser, Subcommand};

/// The Bluetooth side of a phone-side CarPlay sender.
#[derive(Parser)]
#[command(version, args_conflicts_with_subcommands = true)]
struct Cli {
    /// Print the iAP2 profile's SDP record (BlueZ XML) and exit. Touches
    /// nothing.
    #[arg(long)]
    print_sdp_record: bool,
    /// RFCOMM channel for --print-sdp-record.
    #[arg(long, default_value_t = sdp::DEFAULT_CHANNEL, requires = "print_sdp_record")]
    channel: u8,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Car mode: register the profiles and pairing agent, make the adapter
    /// discoverable, and run iAP2 with the cars until Ctrl-C. Changes adapter
    /// state (restored on exit).
    Run {
        /// A chosen car's Bluetooth address (repeatable): it pairs without
        /// asking and may connect. No other device may, unless the user
        /// accepts a new pairing.
        #[arg(long, value_name = "ADDRESS")]
        car: Vec<Mac>,
        /// Start with new pairing on: a device that is not a chosen car may
        /// pair once the user accepts it (`accept <address>`).
        #[arg(long)]
        accept_new: bool,
        /// FIFO to read control lines from (`new on`, `new off`,
        /// `accept <address>`, `reject <address>`); default: stdin.
        #[arg(long, value_name = "PATH")]
        control: Option<PathBuf>,
        /// Adapter to use, such as hci0 (default: the default adapter).
        #[arg(long)]
        adapter: Option<String>,
        /// Name shown to the car (default: the hostname).
        #[arg(long)]
        name: Option<String>,
        /// Force the iAP2 message order: auth-first or identification-first
        /// (default: the order remembered for each car, else auth-first,
        /// switching after the car ignores the first message).
        #[arg(long, value_name = "ORDER")]
        order: Option<Order>,
        /// Start the pairing from the laptop (discover the chosen cars, pair,
        /// trust) instead of waiting for the cars to pair.
        #[arg(long)]
        pair: bool,
        /// Where the per-car orders and the Wi-Fi details file live
        /// (default: ~/.local/state/carscreen/bluetooth).
        #[arg(long, value_name = "DIR")]
        state_dir: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if cli.print_sdp_record {
        print!("{}", sdp::iap2_record(cli.channel));
        return Ok(());
    }
    let Some(Command::Run {
        car,
        accept_new,
        control,
        adapter,
        name,
        order,
        pair,
        state_dir,
    }) = cli.command
    else {
        anyhow::bail!("nothing to do; see --help");
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "carplay_bluetooth=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    Cars::new(car.iter().copied(), accept_new)?;
    let state_dir = state_dir
        .or_else(order::default_state_dir)
        .context("no state directory (HOME unset); pass --state-dir")?;
    bluez::run(bluez::RunOptions {
        cars: car,
        accept_new,
        control,
        adapter,
        name,
        order,
        pair,
        state_dir,
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn run_takes_order_pair_and_state_dir() {
        let cli = Cli::try_parse_from([
            "carplay-bluetooth",
            "run",
            "--car",
            "02:AA:BB:CC:DD:01",
            "--order",
            "identification-first",
            "--pair",
            "--state-dir",
            "/x",
        ])
        .unwrap();
        let Some(Command::Run {
            order,
            pair,
            state_dir,
            ..
        }) = cli.command
        else {
            panic!("not run");
        };
        assert_eq!(order, Some(Order::IdentificationFirst));
        assert!(pair);
        assert_eq!(state_dir, Some(PathBuf::from("/x")));
        let defaults =
            Cli::try_parse_from(["carplay-bluetooth", "run", "--car", "02:AA:BB:CC:DD:01"])
                .unwrap();
        assert!(matches!(
            defaults.command,
            Some(Command::Run {
                order: None,
                pair: false,
                state_dir: None,
                ..
            })
        ));
        assert!(
            Cli::try_parse_from(["carplay-bluetooth", "run", "--car", "x", "--order", "both"])
                .is_err()
        );
    }

    fn run_args(args: &[&str]) -> (Vec<Mac>, bool, Option<PathBuf>) {
        let cli = Cli::try_parse_from(["carplay-bluetooth", "run"].iter().chain(args)).unwrap();
        let Some(Command::Run {
            car,
            accept_new,
            control,
            ..
        }) = cli.command
        else {
            panic!("not run");
        };
        (car, accept_new, control)
    }

    #[test]
    fn run_takes_several_cars_new_pairing_and_a_control_fifo() {
        let (cars, accept_new, control) = run_args(&[
            "--car",
            "02:aa:bb:cc:dd:01",
            "--car",
            "AA:BB:CC:DD:EE:01",
            "--accept-new",
            "--control",
            "/run/x.fifo",
        ]);
        assert_eq!(
            cars,
            [
                "02:AA:BB:CC:DD:01".parse().unwrap(),
                "AA:BB:CC:DD:EE:01".parse().unwrap()
            ]
        );
        assert!(accept_new);
        assert_eq!(control, Some(PathBuf::from("/run/x.fifo")));
        let (cars, accept_new, control) = run_args(&["--car", "02:AA:BB:CC:DD:01"]);
        assert_eq!(cars.len(), 1);
        assert!(!accept_new);
        assert_eq!(control, None);
        let (cars, accept_new, _) = run_args(&["--accept-new"]);
        assert!(cars.is_empty());
        assert!(accept_new);
    }

    #[test]
    fn run_needs_a_car_or_new_pairing() {
        let (cars, accept_new, _) = run_args(&[]);
        assert!(Cars::new(cars, accept_new).is_err());
        let (cars, accept_new, _) = run_args(&["--accept-new"]);
        assert!(Cars::new(cars, accept_new).is_ok());
        assert!(
            Cli::try_parse_from(["carplay-bluetooth", "run", "--car", "02:AA:BB:CC:DD"]).is_err()
        );
    }
}
