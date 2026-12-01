//! BlueZ glue (libs/bluetooth "Runtime registration"): the iAP2 and CarPlay
//! profiles, the adapter settings, the pairing agent, and the RFCOMM
//! connection handed to the link runtime. Who may pair and connect is
//! decided in [`crate::cars`].
//!
//! Running this changes the adapter's alias, pairable and discoverable
//! state (restored on exit) and registers a default pairing agent; with
//! `pair`, it also discovers and pairs with the chosen cars.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use bluer::agent::{Agent, AgentHandle, ReqError, ReqResult};
use bluer::rfcomm::{Profile, ProfileHandle, Role};
use bluer::{Adapter, AdapterEvent, Address, Device, Uuid};
use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::cars::{
    Cars, Command, Effect, FailReason, LinkDecision, Mac, PairingDecision, Prompt, paired_line,
    pairing_failed_line, pairing_line,
};
use crate::control;
use crate::exchange::{ExchangeEvent, PhoneIdentity, WifiDetails};
use crate::order::{Order, OrderPolicy, write_private};
use crate::runner::{RunError, run_link};
use crate::sdp;

/// Highest RFCOMM channel tried for the iAP2 profile.
const LAST_CHANNEL: u8 = 30;
/// How long phone-side pairing looks for the cars in each attempt.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(60);
/// Phone-side pairing attempts per car before giving up (car-side pairing
/// still works afterwards).
const PAIR_ATTEMPTS: u32 = 3;
/// The file in the state directory with the last Wi-Fi details.
pub const WIFI_DETAILS_FILE: &str = "wifi-details.json";

pub struct RunOptions {
    /// The chosen cars: their pairing is confirmed without asking, and they
    /// may connect.
    pub cars: Vec<Mac>,
    /// New pairing starts on: other devices may pair once the user accepts.
    pub accept_new: bool,
    /// The control FIFO; stdin when absent.
    pub control: Option<PathBuf>,
    /// Adapter name such as `hci0`; the default adapter when absent.
    pub adapter: Option<String>,
    /// Adapter alias and DeviceInformationUpdate name; the hostname when
    /// absent.
    pub name: Option<String>,
    /// Forces the message order instead of the per-car policy.
    pub order: Option<Order>,
    /// The laptop starts the pairing to the chosen cars instead of waiting.
    pub pair: bool,
    /// Where the per-car orders and the Wi-Fi details file live.
    pub state_dir: PathBuf,
}

fn addr(car: Mac) -> Address {
    Address(car.0)
}

fn mac(address: Address) -> Mac {
    Mac(address.0)
}

/// Adapter settings saved before car mode and restored after.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AdapterState {
    alias: String,
    pairable: bool,
    discoverable: bool,
    discoverable_timeout: u32,
}

impl AdapterState {
    async fn save(adapter: &Adapter) -> bluer::Result<Self> {
        Ok(Self {
            alias: adapter.alias().await?,
            pairable: adapter.is_pairable().await?,
            discoverable: adapter.is_discoverable().await?,
            discoverable_timeout: adapter.discoverable_timeout().await?,
        })
    }

    async fn apply(&self, adapter: &Adapter) -> bluer::Result<()> {
        adapter.set_alias(self.alias.clone()).await?;
        adapter.set_pairable(self.pairable).await?;
        // The timeout first, so discoverable never runs on the wrong timer.
        adapter
            .set_discoverable_timeout(self.discoverable_timeout)
            .await?;
        adapter.set_discoverable(self.discoverable).await?;
        Ok(())
    }

    fn car_mode(&self, alias: &str) -> Self {
        Self {
            alias: alias.to_owned(),
            pairable: true,
            discoverable: true,
            discoverable_timeout: 0,
        }
    }
}

/// The laptop's hostname, for the alias and the device name.
pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_owned())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "laptop".to_owned())
}

/// Car mode: runs until Ctrl-C or SIGTERM, then undoes everything.
pub async fn run(opts: RunOptions) -> anyhow::Result<()> {
    let cars = Cars::new(opts.cars.iter().copied(), opts.accept_new)?;
    let control = match &opts.control {
        Some(path) => control::read_fifo(path)
            .with_context(|| format!("opening the control FIFO {}", path.display()))?,
        None => control::read_stdin(),
    };
    let session = bluer::Session::new()
        .await
        .context("connecting to bluetoothd")?;
    let adapter = match &opts.adapter {
        Some(name) => session.adapter(name)?,
        None => session.default_adapter().await?,
    };
    if !adapter.is_powered().await? {
        bail!("adapter {} is off", adapter.name());
    }
    let own_address = adapter.address().await?;
    let name = opts.name.clone().unwrap_or_else(hostname);
    let identity = PhoneIdentity::new(name.clone(), &own_address.to_string())?;

    let saved = AdapterState::save(&adapter).await?;
    tracing::info!(?saved, "saved adapter state");

    let car_mode = saved.car_mode(&name);
    let result = serve(
        &session, &adapter, &opts, identity, &car_mode, cars, control,
    )
    .await;

    if let Err(err) = saved.apply(&adapter).await {
        tracing::error!(%err, ?saved, "restoring the adapter state failed");
    } else {
        tracing::info!("adapter state restored");
    }
    // Profile and agent handles unregister from spawned tasks; let them run.
    tokio::time::sleep(Duration::from_millis(500)).await;
    result
}

async fn register_iap2(session: &bluer::Session) -> anyhow::Result<(ProfileHandle, u8)> {
    let uuid: Uuid = sdp::IAP2_UUID.parse()?;
    let mut last_err = None;
    for channel in sdp::DEFAULT_CHANNEL..=LAST_CHANNEL {
        let profile = Profile {
            uuid,
            name: Some(sdp::SERVICE_NAME.to_owned()),
            role: Some(Role::Server),
            channel: Some(channel.into()),
            service_record: Some(sdp::iap2_record(channel)),
            ..Default::default()
        };
        match session.register_profile(profile).await {
            Ok(handle) => return Ok((handle, channel)),
            Err(err) => {
                tracing::warn!(channel, %err, "iAP2 profile registration failed");
                last_err = Some(err);
            }
        }
    }
    Err(last_err.expect("at least one channel tried").into())
}

async fn register_carplay(session: &bluer::Session) -> anyhow::Result<ProfileHandle> {
    let profile = Profile {
        uuid: sdp::CARPLAY_UUID.parse()?,
        name: Some("CarPlay".to_owned()),
        role: Some(Role::Server),
        ..Default::default()
    };
    Ok(session.register_profile(profile).await?)
}

async fn trust(adapter: &Adapter, car: Address) {
    let result = async {
        let device = adapter.device(car)?;
        if !device.is_trusted().await? {
            device.set_trusted(true).await?;
            tracing::info!(%car, "marked the car trusted");
        }
        bluer::Result::Ok(())
    }
    .await;
    if let Err(err) = result {
        tracing::warn!(%car, %err, "could not mark the car trusted");
    }
}

/// A pairing agent request, answered by the main loop.
struct AgentRequest {
    device: Address,
    kind: AgentKind,
    reply: oneshot::Sender<bool>,
}

enum AgentKind {
    /// Numeric comparison with its code, or "just works" with none.
    Pairing {
        code: Option<u32>,
    },
    Service,
}

async fn ask(
    requests: &mpsc::UnboundedSender<AgentRequest>,
    device: Address,
    kind: AgentKind,
) -> ReqResult<()> {
    let (reply, answer) = oneshot::channel();
    if requests
        .send(AgentRequest {
            device,
            kind,
            reply,
        })
        .is_err()
    {
        return Err(ReqError::Rejected);
    }
    match answer.await {
        Ok(true) => Ok(()),
        _ => Err(ReqError::Rejected),
    }
}

/// Hands every pairing and service request to the main loop; PIN and
/// passkey requests are rejected (no callback).
async fn register_agent(
    session: &bluer::Session,
    requests: mpsc::UnboundedSender<AgentRequest>,
) -> anyhow::Result<AgentHandle> {
    let confirm = requests.clone();
    let authorize = requests.clone();
    let service = requests;
    let agent = Agent {
        request_default: true,
        request_confirmation: Some(Box::new(move |req| {
            let requests = confirm.clone();
            Box::pin(async move {
                let code = Some(req.passkey);
                ask(&requests, req.device, AgentKind::Pairing { code }).await
            })
        })),
        request_authorization: Some(Box::new(move |req| {
            let requests = authorize.clone();
            Box::pin(
                async move { ask(&requests, req.device, AgentKind::Pairing { code: None }).await },
            )
        })),
        authorize_service: Some(Box::new(move |req| {
            let requests = service.clone();
            Box::pin(async move { ask(&requests, req.device, AgentKind::Service).await })
        })),
        ..Default::default()
    };
    Ok(session.register_agent(agent).await?)
}

async fn alias(adapter: &Adapter, device: Address) -> String {
    match adapter.device(device) {
        Ok(device) => device.alias().await.unwrap_or_default(),
        Err(_) => String::new(),
    }
}

/// The new pairing waiting for the user's answer, and the agent call to
/// answer.
type Waiting = Option<(Mac, oneshot::Sender<bool>)>;

async fn answer_agent(
    req: AgentRequest,
    adapter: &Adapter,
    cars: &mut Cars,
    waiting: &mut Waiting,
) {
    let device = mac(req.device);
    match req.kind {
        AgentKind::Service => {
            let allowed = cars.may_use_services(device);
            if !allowed {
                tracing::warn!(%device, "refused a service to another device");
            }
            let _ = req.reply.send(allowed);
        }
        AgentKind::Pairing { code } => {
            let name = alias(adapter, req.device).await;
            match cars.pairing_request(device, &name, Instant::now()) {
                PairingDecision::Confirm => {
                    tracing::info!(%device, passkey = ?code, "confirming the car's pairing");
                    trust(adapter, req.device).await;
                    let _ = req.reply.send(true);
                }
                PairingDecision::Ask => {
                    tracing::info!(%device, name, "a new device asks to pair; waiting for the answer");
                    println!("{}", pairing_line(device, code, &name));
                    *waiting = Some((device, req.reply));
                }
                PairingDecision::Refuse(why) => {
                    tracing::warn!(%device, ?why, "refused pairing");
                    let _ = req.reply.send(false);
                }
            }
        }
    }
}

fn pairing_failed(waiting: &mut Waiting, device: Mac, reason: FailReason) {
    if let Some((_, reply)) = waiting.take_if(|(d, _)| *d == device) {
        let _ = reply.send(false);
    }
    tracing::info!(%device, reason = reason.name(), "the new pairing ended");
    println!("{}", pairing_failed_line(device, reason));
}

async fn on_control(line: &str, adapter: &Adapter, cars: &mut Cars, waiting: &mut Waiting) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    let command: Command = match line.parse() {
        Ok(command) => command,
        Err(err) => {
            tracing::warn!(%err, "control line ignored");
            return;
        }
    };
    match cars.command(command, Instant::now()) {
        Effect::Nothing => {
            tracing::info!(line, new_pairing = cars.new_pairing_on(), "control line");
        }
        Effect::Ignored(why) => tracing::warn!(line, why, "control line ignored"),
        Effect::Confirm(device) => {
            tracing::info!(%device, "the user accepted the new pairing");
            trust(adapter, addr(device)).await;
            if let Some((_, reply)) = waiting.take_if(|(d, _)| *d == device) {
                let _ = reply.send(true);
            }
        }
        Effect::Fail(device, reason) => pairing_failed(waiting, device, reason),
    }
}

async fn device_state(adapter: &Adapter, car: Address) -> (bool, bool, bool) {
    let Ok(device) = adapter.device(car) else {
        return (false, false, false);
    };
    let connected = device.is_connected().await.unwrap_or(false);
    let paired = device.is_paired().await.unwrap_or(false);
    let trusted = device.is_trusted().await.unwrap_or(false);
    (connected, paired, trusted)
}

/// The Wi-Fi details as the JSON object written to the details file.
fn details_json(details: &WifiDetails) -> serde_json::Value {
    serde_json::json!({
        "ssid": details.ssid,
        "passphrase": details.passphrase,
        "channel": details.channel,
        "ipv6": details.ipv6,
        "port": details.airplay_port(),
        "homekit_id": details.homekit_id,
    })
}

/// Writes the details to a user-only file and returns its path.
fn write_details(state_dir: &Path, details: &WifiDetails) -> std::io::Result<PathBuf> {
    let path = state_dir.join(WIFI_DETAILS_FILE);
    let text =
        serde_json::to_string_pretty(&details_json(details)).map_err(std::io::Error::other)?;
    write_private(&path, format!("{text}\n").as_bytes())?;
    Ok(path)
}

/// The stdout line: the passphrase stays in the details file.
fn wifi_line(details: &WifiDetails, details_path: &Path, car: Mac) -> String {
    let opt = |v: &Option<String>| v.clone().unwrap_or_default();
    format!(
        "wifi ssid={:?} details={:?} channel={} ipv6={} port={} homekit_id={} car={car}",
        details.ssid,
        details_path.display().to_string(),
        details.channel.map(|c| c.to_string()).unwrap_or_default(),
        opt(&details.ipv6),
        details.airplay_port(),
        opt(&details.homekit_id),
    )
}

fn report(state_dir: &Path, details: &WifiDetails, car: Mac) {
    let path = match write_details(state_dir, details) {
        Ok(path) => path,
        Err(err) => {
            tracing::error!(%err, dir = %state_dir.display(), "writing the Wi-Fi details failed");
            PathBuf::new()
        }
    };
    println!("{}", wifi_line(details, &path, car));
}

/// Waits for one of `cars` to show up in discovery (present now, not just
/// cached) and returns its device.
async fn discover(adapter: &Adapter, cars: &[Address]) -> anyhow::Result<Device> {
    let mut events = adapter.discover_devices_with_changes().await?;
    while let Some(event) = events.next().await {
        if let AdapterEvent::DeviceAdded(addr) = event
            && cars.contains(&addr)
        {
            let device = adapter.device(addr)?;
            if device.rssi().await?.is_some() {
                return Ok(device);
            }
        }
    }
    bail!("discovery ended")
}

async fn is_paired(adapter: &Adapter, car: Address) -> bool {
    match adapter.device(car) {
        Ok(device) => device.is_paired().await.unwrap_or(false),
        Err(_) => false,
    }
}

/// One discovery for all of `cars`; pairs the first that shows up. The
/// error names the car when one was found.
async fn pair_once(
    adapter: &Adapter,
    cars: &[Address],
) -> Result<Address, (Option<Address>, anyhow::Error)> {
    tracing::info!(?cars, "looking for the cars to pair");
    let device = match tokio::time::timeout(DISCOVERY_TIMEOUT, discover(adapter, cars)).await {
        Ok(Ok(device)) => device,
        Ok(Err(err)) => return Err((None, err)),
        Err(_) => {
            return Err((
                None,
                anyhow!("no car showed up within {DISCOVERY_TIMEOUT:?}"),
            ));
        }
    };
    let car = device.address();
    tracing::info!(%car, "found the car; pairing");
    match device.pair().await {
        Ok(()) => Ok(car),
        Err(err) => Err((Some(car), anyhow::Error::from(err).context("pairing"))),
    }
}

/// Phone-side pairing: look for the chosen cars that are not paired yet,
/// pair whichever shows up (the agent confirms only chosen cars), then
/// trust it.
async fn pair_with_cars(adapter: Adapter, cars: Vec<Address>) {
    let mut left = cars;
    let mut failures: HashMap<Address, u32> = HashMap::new();
    loop {
        let mut wanted = Vec::new();
        for car in left.clone() {
            // Cars that search for phones pair from their side while we look for them.
            if is_paired(&adapter, car).await {
                tracing::info!(%car, "already paired with the car");
                trust(&adapter, car).await;
                left.retain(|&c| c != car);
            } else if failures.get(&car).copied().unwrap_or(0) < PAIR_ATTEMPTS {
                wanted.push(car);
            }
        }
        if wanted.is_empty() {
            break;
        }
        match pair_once(&adapter, &wanted).await {
            Ok(car) => {
                tracing::info!(%car, "paired with the car");
                trust(&adapter, car).await;
                left.retain(|&c| c != car);
            }
            Err((Some(car), _)) if is_paired(&adapter, car).await => {
                tracing::info!(%car, "the car paired from its side");
                trust(&adapter, car).await;
                left.retain(|&c| c != car);
            }
            Err((found, err)) => {
                for car in found.map_or(wanted, |car| vec![car]) {
                    let attempt = failures.entry(car).or_default();
                    *attempt += 1;
                    tracing::warn!(%car, attempt = *attempt, "pairing failed: {err:#}");
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
    for car in left {
        tracing::warn!(%car, "gave up pairing from the laptop; the car can still pair");
    }
}

/// Logs how an iAP2 run ended and feeds the order policy.
fn finished(
    result: Result<Result<(), RunError>, tokio::task::JoinError>,
    policy: &mut OrderPolicy,
    car: Mac,
) {
    match result {
        Ok(Ok(())) => tracing::info!(%car, "the car closed iAP2"),
        Ok(Err(RunError::FirstMessageUnacknowledged { order })) => {
            let next = policy.unacknowledged(&car.to_string(), order);
            tracing::warn!(
                %car,
                tried = %order,
                next = %next,
                "the car never acknowledged the first control message; next attempt uses {next}"
            );
        }
        Ok(Err(err)) => tracing::warn!(%car, %err, "iAP2 ended"),
        Err(err) if err.is_cancelled() => {}
        Err(err) => tracing::warn!(%car, %err, "iAP2 task failed"),
    }
}

/// The iAP2 link that is up, and the order it uses.
struct Runner {
    car: Mac,
    order: Order,
    task: JoinHandle<Result<(), RunError>>,
}

/// Ends `runner` (aborting it if still running) and frees the link.
async fn end_runner(runner: Runner, policy: &mut OrderPolicy, cars: &mut Cars) {
    if !runner.task.is_finished() {
        runner.task.abort();
    }
    // A run that already ended still informs the order.
    finished(runner.task.await, policy, runner.car);
    cars.link_ended(runner.car);
}

async fn reconnect(adapter: Adapter, car: Address) {
    if let Ok(device) = adapter.device(car) {
        let _ = device.disconnect().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Err(err) = device.connect().await {
            tracing::warn!(%car, %err, "reconnecting the car failed");
        }
    }
}

async fn serve(
    session: &bluer::Session,
    adapter: &Adapter,
    opts: &RunOptions,
    identity: PhoneIdentity,
    car_mode: &AdapterState,
    mut cars: Cars,
    mut control: mpsc::UnboundedReceiver<String>,
) -> anyhow::Result<()> {
    let mut policy = OrderPolicy::new(Some(&opts.state_dir), opts.order);
    // The record must be there before the car pairs.
    let (mut iap2, channel) = register_iap2(session).await?;
    tracing::info!(channel, "registered the iAP2 profile");
    let mut carplay = register_carplay(session).await?;
    let (agent_tx, mut agent_rx) = mpsc::unbounded_channel();
    let _agent = register_agent(session, agent_tx).await?;
    car_mode.apply(adapter).await?;
    let chosen: Vec<Address> = cars.chosen().iter().copied().map(addr).collect();
    let new_pairing = cars.new_pairing_on();
    let pairing = if opts.pair && !chosen.is_empty() {
        tracing::info!(alias = %car_mode.alias, cars = ?chosen, new_pairing, "discoverable; pairing with the cars");
        Some(tokio::spawn(pair_with_cars(adapter.clone(), chosen)))
    } else {
        tracing::info!(alias = %car_mode.alias, cars = ?chosen, new_pairing, "discoverable; waiting for the cars");
        None
    };

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<(Mac, ExchangeEvent)>();
    let mut runner: Option<Runner> = None;
    let mut waiting: Waiting = None;
    let mut prompts: HashMap<Mac, Prompt> = HashMap::new();
    let mut was_connected: HashMap<Mac, bool> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = sigterm.recv() => break,
            Some(req) = agent_rx.recv() => answer_agent(req, adapter, &mut cars, &mut waiting).await,
            Some(line) = control.recv() => on_control(&line, adapter, &mut cars, &mut waiting).await,
            Some(req) = iap2.next() => {
                let car = mac(req.device());
                if runner.as_ref().is_some_and(|r| r.task.is_finished()) {
                    end_runner(runner.take().expect("checked"), &mut policy, &mut cars).await;
                }
                if let LinkDecision::Refuse(why) = cars.iap2_request(car) {
                    tracing::warn!(device = %car, ?why, "refused iAP2");
                    req.reject(bluer::rfcomm::ReqError::Rejected);
                    continue;
                }
                match req.accept() {
                    Ok(stream) => {
                        if let Some(old) = runner.take() {
                            end_runner(old, &mut policy, &mut cars).await;
                        }
                        let order = policy.order_for(&car.to_string());
                        tracing::info!(%car, %order, "the car opened iAP2");
                        cars.link_opened(car);
                        prompts.entry(car).or_default().link_opened();
                        // Tags the runner's events with its car.
                        let (tx, mut rx) = mpsc::unbounded_channel();
                        let events = events_tx.clone();
                        tokio::spawn(async move {
                            while let Some(event) = rx.recv().await {
                                if events.send((car, event)).is_err() {
                                    break;
                                }
                            }
                        });
                        let task = tokio::spawn(run_link(stream, identity.clone(), order, tx));
                        runner = Some(Runner { car, order, task });
                    }
                    Err(err) => tracing::warn!(%car, %err, "accepting iAP2 failed"),
                }
            }
            Some(req) = carplay.next() => {
                req.reject(bluer::rfcomm::ReqError::Rejected);
            }
            Some((car, event)) = events_rx.recv() => match event {
                ExchangeEvent::Wifi(details) => {
                    cars.wifi(car);
                    report(&opts.state_dir, &details, car);
                    let key = car.to_string();
                    let order = match &runner {
                        Some(r) if r.car == car => r.order,
                        _ => policy.order_for(&key),
                    };
                    match policy.succeeded(&key, order) {
                        Ok(()) => tracing::info!(%car, %order, "remembered the order for this car"),
                        Err(err) => tracing::warn!(%car, %err, "could not save the order for this car"),
                    }
                }
                other => tracing::info!(%car, ?other, "exchange"),
            },
            _ = tick.tick() => {
                if runner.as_ref().is_some_and(|r| r.task.is_finished()) {
                    end_runner(runner.take().expect("checked"), &mut policy, &mut cars).await;
                }
                if let Some(device) = cars.bonding()
                    && is_paired(adapter, addr(device)).await
                    && let Some(name) = cars.bonded(device)
                {
                    tracing::info!(%device, "the new car is paired");
                    trust(adapter, addr(device)).await;
                    println!("{}", paired_line(device, &name));
                }
                let now = Instant::now();
                if let Some((device, reason)) = cars.expire(now) {
                    pairing_failed(&mut waiting, device, reason);
                }
                let link_up = cars.link().is_some();
                for car in cars.prompted() {
                    let address = addr(car);
                    let (connected, paired, trusted) = device_state(adapter, address).await;
                    if paired && !trusted {
                        trust(adapter, address).await;
                    }
                    if was_connected.insert(car, connected) != Some(connected) {
                        let iap2 = cars.link() == Some(car);
                        tracing::info!(%car, connected, paired, iap2, "car connection changed");
                    }
                    let prompt = prompts.entry(car).or_default();
                    let waited = prompt.wait();
                    if prompt.tick(now, connected, link_up) {
                        tracing::info!(%car, ?waited, "no iAP2 from the car; reconnecting it");
                        tokio::spawn(reconnect(adapter.clone(), address));
                    }
                }
            }
        }
    }

    tracing::info!("stopping car mode");
    if let Some(runner) = runner {
        runner.task.abort();
    }
    if let Some(pairing) = pairing {
        pairing.abort();
    }
    drop(iap2);
    drop(carplay);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn car_mode_is_pairable_and_discoverable_without_timeout() {
        let saved = AdapterState {
            alias: "old".into(),
            pairable: false,
            discoverable: false,
            discoverable_timeout: 180,
        };
        assert_eq!(
            saved.car_mode("laptop"),
            AdapterState {
                alias: "laptop".into(),
                pairable: true,
                discoverable: true,
                discoverable_timeout: 0,
            }
        );
    }

    #[test]
    fn the_wifi_line_points_at_a_private_details_file() {
        let dir = crate::order::tests::temp_dir("details");
        let details = WifiDetails {
            ssid: "Car \"1\"".into(),
            passphrase: Some("secret-pass".into()),
            channel: Some(149),
            ipv6: Some("fe80::1".into()),
            port: None,
            homekit_id: Some("hk".into()),
        };
        let path = write_details(&dir, &details).unwrap();
        assert_eq!(path, dir.join(WIFI_DETAILS_FILE));
        let car: Mac = "02:aa:bb:cc:dd:01".parse().unwrap();
        let line = wifi_line(&details, &path, car);
        assert!(!line.contains("secret-pass"), "{line}");
        assert!(!line.contains("passphrase"), "{line}");
        assert_eq!(
            line,
            format!(
                r#"wifi ssid="Car \"1\"" details={:?} channel=149 ipv6=fe80::1 port=7000 homekit_id=hk car=02:AA:BB:CC:DD:01"#,
                path.display().to_string()
            )
        );
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["ssid"], "Car \"1\"");
        assert_eq!(json["passphrase"], "secret-pass");
        assert_eq!(json["channel"], 149);
        assert_eq!(json["port"], 7000);
        assert_eq!(json["homekit_id"], "hk");
        // Rewritten in place on the next report.
        write_details(&dir, &details).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn uuids_parse() {
        assert!(sdp::IAP2_UUID.parse::<Uuid>().is_ok());
        assert!(sdp::CARPLAY_UUID.parse::<Uuid>().is_ok());
    }
}
