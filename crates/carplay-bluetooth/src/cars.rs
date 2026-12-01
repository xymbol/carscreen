//! Which devices car mode serves (libs/bluetooth "Several cars and new
//! pairings"): the chosen cars, the one new pairing waiting for the user,
//! the one iAP2 link at a time, the car the run belongs to, the reconnect
//! prompt's timing, and the stdout lines. No I/O: the BlueZ glue asks and
//! acts.

use std::fmt;
use std::str::FromStr;
use std::time::{Duration, Instant};

/// How long a new pairing waits for the user's answer.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// How long an accepted pairing gets to complete the bond.
pub const BOND_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connected car gets to open iAP before it is reconnected.
pub const FIRST_IAP_WAIT: Duration = Duration::from_secs(20);
/// The longest wait between reconnects.
pub const MAX_IAP_WAIT: Duration = Duration::from_secs(60);

/// A Bluetooth address. Parses in either case, prints in upper case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mac(pub [u8; 6]);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a Bluetooth address")]
pub struct BadMac(String);

impl FromStr for Mac {
    type Err = BadMac;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || BadMac(s.to_owned());
        let mut bytes = [0u8; 6];
        let mut parts = s.split(':');
        for byte in &mut bytes {
            let part = parts.next().ok_or_else(bad)?;
            if part.len() != 2 {
                return Err(bad());
            }
            *byte = u8::from_str_radix(part, 16).map_err(|_| bad())?;
        }
        if parts.next().is_some() {
            return Err(bad());
        }
        Ok(Mac(bytes))
    }
}

impl fmt::Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

/// A control line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    NewOn,
    NewOff,
    Accept(Mac),
    Reject(Mac),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown control line {0:?}")]
pub struct UnknownCommand(String);

impl FromStr for Command {
    type Err = UnknownCommand;

    fn from_str(line: &str) -> Result<Self, Self::Err> {
        let unknown = || UnknownCommand(line.to_owned());
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["new", "on"] => Ok(Command::NewOn),
            ["new", "off"] => Ok(Command::NewOff),
            ["accept", addr] => addr.parse().map(Command::Accept).map_err(|_| unknown()),
            ["reject", addr] => addr.parse().map(Command::Reject).map_err(|_| unknown()),
            _ => Err(unknown()),
        }
    }
}

/// Why a new pairing ended without a bond.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailReason {
    /// The user rejected it.
    Rejected,
    /// No answer within [`ANSWER_TIMEOUT`].
    Timeout,
    /// New pairing was turned off while it waited.
    Cancelled,
    /// The bond did not complete.
    Failed,
}

impl FailReason {
    pub const fn name(self) -> &'static str {
        match self {
            FailReason::Rejected => "rejected",
            FailReason::Timeout => "timeout",
            FailReason::Cancelled => "cancelled",
            FailReason::Failed => "failed",
        }
    }
}

/// `pairing device=<address> code=<six digits> name="<name>"`; `code=` is
/// empty for a pairing with nothing to compare.
pub fn pairing_line(device: Mac, code: Option<u32>, name: &str) -> String {
    let code = code.map(|c| format!("{c:06}")).unwrap_or_default();
    format!("pairing device={device} code={code} name={name:?}")
}

pub fn paired_line(device: Mac, name: &str) -> String {
    format!("paired device={device} name={name:?}")
}

pub fn pairing_failed_line(device: Mac, reason: FailReason) -> String {
    format!("pairing-failed device={device} reason={}", reason.name())
}

/// What to do with a device's pairing request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingDecision {
    /// A chosen car: confirm and trust it.
    Confirm,
    /// A new device: print the `pairing` line and wait for the answer.
    Ask,
    Refuse(PairingRefusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingRefusal {
    /// Not a chosen car, and new pairing is off.
    NewPairingOff,
    /// Another new pairing is under way.
    Busy(Mac),
}

/// What a control line or the clock asks the glue to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Only the state changed.
    Nothing,
    /// The user accepted: trust the device and confirm its pairing.
    Confirm(Mac),
    /// Refuse the waiting pairing (if still waiting) and print the
    /// `pairing-failed` line.
    Fail(Mac, FailReason),
    /// Logged and ignored.
    Ignored(&'static str),
}

/// Whether an iAP2 connection may open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkDecision {
    Accept,
    /// The same car again: the new link replaces its old one.
    Replace,
    Refuse(LinkRefusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkRefusal {
    /// Neither chosen nor accepted.
    NotChosen,
    /// Another car's link is up.
    Busy(Mac),
    /// The run belongs to another car, which sent its Wi-Fi details.
    Taken(Mac),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Waiting { until: Instant },
    Bonding { until: Instant },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NewPairing {
    device: Mac,
    name: String,
    stage: Stage,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no car to serve: pass --car, or --accept-new to pair a new one")]
pub struct NoCars;

/// The devices car mode serves, and the decisions about them.
#[derive(Debug)]
pub struct Cars {
    chosen: Vec<Mac>,
    new_on: bool,
    new_pairing: Option<NewPairing>,
    link: Option<Mac>,
    owner: Option<Mac>,
}

impl Cars {
    /// Zero cars is valid only with new pairing on.
    pub fn new(chosen: impl IntoIterator<Item = Mac>, accept_new: bool) -> Result<Self, NoCars> {
        let mut cars: Vec<Mac> = Vec::new();
        for car in chosen {
            if !cars.contains(&car) {
                cars.push(car);
            }
        }
        if cars.is_empty() && !accept_new {
            return Err(NoCars);
        }
        Ok(Self {
            chosen: cars,
            new_on: accept_new,
            new_pairing: None,
            link: None,
            owner: None,
        })
    }

    /// The chosen cars, including those the user accepted during the run.
    pub fn chosen(&self) -> &[Mac] {
        &self.chosen
    }

    pub fn is_chosen(&self, device: Mac) -> bool {
        self.chosen.contains(&device)
    }

    pub fn new_pairing_on(&self) -> bool {
        self.new_on
    }

    /// The car whose Wi-Fi details the run has, if any.
    pub fn owner(&self) -> Option<Mac> {
        self.owner
    }

    /// The car whose iAP2 link is up, if any.
    pub fn link(&self) -> Option<Mac> {
        self.link
    }

    /// The device whose accepted pairing is bonding.
    pub fn bonding(&self) -> Option<Mac> {
        self.new_pairing
            .as_ref()
            .filter(|p| matches!(p.stage, Stage::Bonding { .. }))
            .map(|p| p.device)
    }

    /// A device asks to pair; `name` is its alias, kept for the lines.
    pub fn pairing_request(&mut self, device: Mac, name: &str, now: Instant) -> PairingDecision {
        if self.is_chosen(device) {
            return PairingDecision::Confirm;
        }
        if !self.new_on {
            return PairingDecision::Refuse(PairingRefusal::NewPairingOff);
        }
        if let Some(pending) = &self.new_pairing {
            return PairingDecision::Refuse(PairingRefusal::Busy(pending.device));
        }
        self.new_pairing = Some(NewPairing {
            device,
            name: name.to_owned(),
            stage: Stage::Waiting {
                until: now + ANSWER_TIMEOUT,
            },
        });
        PairingDecision::Ask
    }

    fn waiting(&self, device: Mac) -> bool {
        self.new_pairing
            .as_ref()
            .is_some_and(|p| p.device == device && matches!(p.stage, Stage::Waiting { .. }))
    }

    pub fn command(&mut self, command: Command, now: Instant) -> Effect {
        match command {
            Command::NewOn => {
                self.new_on = true;
                Effect::Nothing
            }
            Command::NewOff => {
                self.new_on = false;
                match self.new_pairing.take() {
                    Some(p) if matches!(p.stage, Stage::Waiting { .. }) => {
                        Effect::Fail(p.device, FailReason::Cancelled)
                    }
                    other => {
                        // A bond already under way finishes.
                        self.new_pairing = other;
                        Effect::Nothing
                    }
                }
            }
            Command::Accept(device) => {
                if !self.waiting(device) {
                    return Effect::Ignored("no pairing from that device is waiting");
                }
                let pending = self.new_pairing.as_mut().expect("waiting");
                pending.stage = Stage::Bonding {
                    until: now + BOND_TIMEOUT,
                };
                self.chosen.push(device);
                Effect::Confirm(device)
            }
            Command::Reject(device) => {
                if !self.waiting(device) {
                    return Effect::Ignored("no pairing from that device is waiting");
                }
                self.new_pairing = None;
                Effect::Fail(device, FailReason::Rejected)
            }
        }
    }

    /// Ends a new pairing whose time is up: no answer, or no bond.
    pub fn expire(&mut self, now: Instant) -> Option<(Mac, FailReason)> {
        let pending = self.new_pairing.as_ref()?;
        let reason = match pending.stage {
            Stage::Waiting { until } if now >= until => FailReason::Timeout,
            Stage::Bonding { until } if now >= until => FailReason::Failed,
            _ => return None,
        };
        let device = pending.device;
        if reason == FailReason::Failed {
            self.forget(device);
        }
        self.new_pairing = None;
        Some((device, reason))
    }

    /// The accepted device is now paired; returns its name for the
    /// `paired` line.
    pub fn bonded(&mut self, device: Mac) -> Option<String> {
        if self.bonding() != Some(device) {
            return None;
        }
        self.new_pairing.take().map(|p| p.name)
    }

    fn forget(&mut self, device: Mac) {
        if self.owner != Some(device) && self.link != Some(device) {
            self.chosen.retain(|&c| c != device);
        }
    }

    /// Whether `device` may use the laptop's services (profile connections).
    pub fn may_use_services(&self, device: Mac) -> bool {
        self.is_chosen(device)
    }

    /// Whether an iAP2 connection from `device` may open. Call
    /// [`Cars::link_opened`] once it has.
    pub fn iap2_request(&self, device: Mac) -> LinkDecision {
        if !self.is_chosen(device) {
            return LinkDecision::Refuse(LinkRefusal::NotChosen);
        }
        if let Some(owner) = self.owner
            && owner != device
        {
            return LinkDecision::Refuse(LinkRefusal::Taken(owner));
        }
        match self.link {
            Some(other) if other != device => LinkDecision::Refuse(LinkRefusal::Busy(other)),
            Some(_) => LinkDecision::Replace,
            None => LinkDecision::Accept,
        }
    }

    pub fn link_opened(&mut self, device: Mac) {
        self.link = Some(device);
    }

    pub fn link_ended(&mut self, device: Mac) {
        if self.link == Some(device) {
            self.link = None;
        }
    }

    /// `device` sent its Wi-Fi details: the run is now its.
    pub fn wifi(&mut self, device: Mac) {
        self.owner.get_or_insert(device);
    }

    /// The cars that get the reconnect prompt: every chosen car, or only the
    /// car the run belongs to.
    pub fn prompted(&self) -> Vec<Mac> {
        match self.owner {
            Some(owner) => vec![owner],
            None => self.chosen.clone(),
        }
    }
}

/// One car's reconnect prompt (libs/bluetooth "The iAP2 exchange" step 2):
/// a car connected without iAP2 for the wait is reconnected, and the wait
/// doubles up to [`MAX_IAP_WAIT`].
#[derive(Debug, Clone)]
pub struct Prompt {
    connected_since: Option<Instant>,
    wait: Duration,
}

impl Default for Prompt {
    fn default() -> Self {
        Self {
            connected_since: None,
            wait: FIRST_IAP_WAIT,
        }
    }
}

impl Prompt {
    /// Once a second: returns true when the car should be reconnected now.
    /// `link_up` is whether any car's iAP2 link is up.
    pub fn tick(&mut self, now: Instant, connected: bool, link_up: bool) -> bool {
        if !connected || link_up {
            self.connected_since = None;
            return false;
        }
        let since = *self.connected_since.get_or_insert(now);
        if now.duration_since(since) < self.wait {
            return false;
        }
        self.connected_since = None;
        self.wait = (self.wait * 2).min(MAX_IAP_WAIT);
        true
    }

    /// The car opened iAP2: back to the first wait.
    pub fn link_opened(&mut self) {
        self.wait = FIRST_IAP_WAIT;
    }

    pub fn wait(&self) -> Duration {
        self.wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Mac = Mac([0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x01]);
    const B: Mac = Mac([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01]);
    const NEW: Mac = Mac([0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    const OTHER: Mac = Mac([0x00, 0x11, 0x22, 0x33, 0x44, 0x66]);

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn addresses_parse_in_either_case_and_print_upper_case() {
        let mac: Mac = "02:aa:bb:CC:DD:01".parse().unwrap();
        assert_eq!(mac, A);
        assert_eq!(mac.to_string(), "02:AA:BB:CC:DD:01");
        for bad in [
            "",
            "02:AA:BB:CC:DD",
            "02:AA:BB:CC:DD:01:01",
            "02:AA:BB:CC:DD:G1",
            "2:AA:BB:CC:DD:01",
            "02-AA-BB-CC-DD-01",
        ] {
            assert!(bad.parse::<Mac>().is_err(), "{bad}");
        }
    }

    #[test]
    fn control_lines_parse() {
        assert_eq!("new on".parse(), Ok(Command::NewOn));
        assert_eq!("  new   off \r".parse(), Ok(Command::NewOff));
        assert_eq!("accept 00:11:22:33:44:55".parse(), Ok(Command::Accept(NEW)));
        assert_eq!("reject aa:bb:cc:dd:ee:01".parse(), Ok(Command::Reject(B)));
        for bad in [
            "",
            "new",
            "new maybe",
            "accept",
            "accept nope",
            "ACCEPT 00:11:22:33:44:55",
            "accept 00:11:22:33:44:55 now",
        ] {
            assert!(bad.parse::<Command>().is_err(), "{bad}");
        }
    }

    #[test]
    fn stdout_lines_quote_the_name_like_the_ssid() {
        assert_eq!(
            pairing_line(NEW, Some(42), "Car \"1\"\n"),
            r#"pairing device=00:11:22:33:44:55 code=000042 name="Car \"1\"\n""#
        );
        assert_eq!(
            pairing_line(NEW, None, "Toyota"),
            r#"pairing device=00:11:22:33:44:55 code= name="Toyota""#
        );
        assert_eq!(
            paired_line(NEW, "Toyota"),
            r#"paired device=00:11:22:33:44:55 name="Toyota""#
        );
        for (reason, text) in [
            (FailReason::Rejected, "rejected"),
            (FailReason::Timeout, "timeout"),
            (FailReason::Cancelled, "cancelled"),
            (FailReason::Failed, "failed"),
        ] {
            assert_eq!(
                pairing_failed_line(NEW, reason),
                format!("pairing-failed device=00:11:22:33:44:55 reason={text}")
            );
        }
    }

    #[test]
    fn zero_cars_needs_new_pairing() {
        assert_eq!(Cars::new([], false).unwrap_err(), NoCars);
        let cars = Cars::new([], true).unwrap();
        assert!(cars.chosen().is_empty());
        assert!(cars.new_pairing_on());
        let cars = Cars::new([A, B, A], false).unwrap();
        assert_eq!(cars.chosen(), [A, B]);
        assert!(!cars.new_pairing_on());
    }

    #[test]
    fn chosen_cars_pair_without_asking_and_others_are_refused_while_new_pairing_is_off() {
        let now = Instant::now();
        let mut cars = Cars::new([A, B], false).unwrap();
        assert_eq!(cars.pairing_request(A, "A", now), PairingDecision::Confirm);
        assert_eq!(cars.pairing_request(B, "B", now), PairingDecision::Confirm);
        assert_eq!(
            cars.pairing_request(NEW, "new", now),
            PairingDecision::Refuse(PairingRefusal::NewPairingOff)
        );
        assert!(cars.may_use_services(A));
        assert!(!cars.may_use_services(NEW));
        assert_eq!(
            cars.iap2_request(NEW),
            LinkDecision::Refuse(LinkRefusal::NotChosen)
        );
    }

    #[test]
    fn an_accepted_device_becomes_a_chosen_car_once_bonded() {
        let now = Instant::now();
        let mut cars = Cars::new([A], false).unwrap();
        assert_eq!(cars.command(Command::NewOn, now), Effect::Nothing);
        assert_eq!(
            cars.pairing_request(NEW, "Toyota", now),
            PairingDecision::Ask
        );
        assert!(!cars.may_use_services(NEW));
        assert_eq!(
            cars.command(Command::Accept(NEW), now + secs(5)),
            Effect::Confirm(NEW)
        );
        assert!(cars.is_chosen(NEW));
        assert!(cars.may_use_services(NEW));
        assert_eq!(cars.bonding(), Some(NEW));
        assert_eq!(cars.iap2_request(NEW), LinkDecision::Accept);
        assert_eq!(cars.bonded(OTHER), None);
        assert_eq!(cars.bonded(NEW).as_deref(), Some("Toyota"));
        assert_eq!(cars.bonding(), None);
        assert!(cars.is_chosen(NEW));
        assert_eq!(cars.prompted(), [A, NEW]);
        // Later pairings from it are confirmed without asking.
        assert_eq!(
            cars.pairing_request(NEW, "Toyota", now),
            PairingDecision::Confirm
        );
        assert_eq!(cars.expire(now + secs(600)), None);
    }

    #[test]
    fn only_one_new_pairing_at_a_time() {
        let now = Instant::now();
        let mut cars = Cars::new([], true).unwrap();
        assert_eq!(cars.pairing_request(NEW, "new", now), PairingDecision::Ask);
        assert_eq!(
            cars.pairing_request(OTHER, "other", now),
            PairingDecision::Refuse(PairingRefusal::Busy(NEW))
        );
        assert_eq!(
            cars.pairing_request(NEW, "new", now),
            PairingDecision::Refuse(PairingRefusal::Busy(NEW))
        );
        // Still busy while the accepted one bonds.
        cars.command(Command::Accept(NEW), now);
        assert_eq!(
            cars.pairing_request(OTHER, "other", now),
            PairingDecision::Refuse(PairingRefusal::Busy(NEW))
        );
        cars.bonded(NEW);
        assert_eq!(
            cars.pairing_request(OTHER, "other", now),
            PairingDecision::Ask
        );
    }

    #[test]
    fn rejected_new_pairing() {
        let now = Instant::now();
        let mut cars = Cars::new([], true).unwrap();
        cars.pairing_request(NEW, "new", now);
        assert_eq!(
            cars.command(Command::Reject(NEW), now),
            Effect::Fail(NEW, FailReason::Rejected)
        );
        assert!(!cars.is_chosen(NEW));
        assert_eq!(
            cars.pairing_request(OTHER, "other", now),
            PairingDecision::Ask
        );
    }

    #[test]
    fn answers_for_a_device_that_is_not_waiting_are_ignored() {
        let now = Instant::now();
        let mut cars = Cars::new([A], true).unwrap();
        assert!(matches!(
            cars.command(Command::Accept(NEW), now),
            Effect::Ignored(_)
        ));
        assert!(matches!(
            cars.command(Command::Reject(A), now),
            Effect::Ignored(_)
        ));
        cars.pairing_request(NEW, "new", now);
        assert!(matches!(
            cars.command(Command::Accept(OTHER), now),
            Effect::Ignored(_)
        ));
        assert_eq!(
            cars.command(Command::Accept(NEW), now),
            Effect::Confirm(NEW)
        );
        // Bonding is no longer waiting.
        assert!(matches!(
            cars.command(Command::Reject(NEW), now),
            Effect::Ignored(_)
        ));
        assert!(matches!(
            cars.command(Command::Accept(NEW), now),
            Effect::Ignored(_)
        ));
        assert_eq!(cars.bonding(), Some(NEW));
    }

    #[test]
    fn no_answer_within_sixty_seconds_times_out() {
        let now = Instant::now();
        let mut cars = Cars::new([], true).unwrap();
        cars.pairing_request(NEW, "new", now);
        assert_eq!(cars.expire(now + secs(59)), None);
        assert_eq!(
            cars.expire(now + ANSWER_TIMEOUT),
            Some((NEW, FailReason::Timeout))
        );
        assert_eq!(cars.expire(now + secs(120)), None);
        assert!(matches!(
            cars.command(Command::Accept(NEW), now),
            Effect::Ignored(_)
        ));
    }

    #[test]
    fn turning_new_pairing_off_cancels_the_waiting_one_but_not_a_bond() {
        let now = Instant::now();
        let mut cars = Cars::new([], true).unwrap();
        cars.pairing_request(NEW, "new", now);
        assert_eq!(
            cars.command(Command::NewOff, now),
            Effect::Fail(NEW, FailReason::Cancelled)
        );
        assert_eq!(
            cars.pairing_request(OTHER, "other", now),
            PairingDecision::Refuse(PairingRefusal::NewPairingOff)
        );
        cars.command(Command::NewOn, now);
        cars.pairing_request(OTHER, "other", now);
        cars.command(Command::Accept(OTHER), now);
        assert_eq!(cars.command(Command::NewOff, now), Effect::Nothing);
        assert_eq!(cars.bonded(OTHER).as_deref(), Some("other"));
        assert!(cars.is_chosen(OTHER));
    }

    #[test]
    fn a_bond_that_does_not_complete_fails_and_is_forgotten() {
        let now = Instant::now();
        let mut cars = Cars::new([A], true).unwrap();
        cars.pairing_request(NEW, "new", now);
        cars.command(Command::Accept(NEW), now + secs(10));
        assert_eq!(cars.expire(now + secs(39)), None);
        assert_eq!(
            cars.expire(now + secs(10) + BOND_TIMEOUT),
            Some((NEW, FailReason::Failed))
        );
        assert!(!cars.is_chosen(NEW));
        assert_eq!(cars.bonded(NEW), None);
        assert_eq!(cars.chosen(), [A]);
    }

    #[test]
    fn one_link_at_a_time() {
        let mut cars = Cars::new([A, B], false).unwrap();
        assert_eq!(cars.iap2_request(A), LinkDecision::Accept);
        cars.link_opened(A);
        assert_eq!(cars.iap2_request(A), LinkDecision::Replace);
        assert_eq!(
            cars.iap2_request(B),
            LinkDecision::Refuse(LinkRefusal::Busy(A))
        );
        cars.link_ended(B);
        assert_eq!(cars.link(), Some(A));
        cars.link_ended(A);
        assert_eq!(cars.link(), None);
        assert_eq!(cars.iap2_request(B), LinkDecision::Accept);
    }

    #[test]
    fn the_run_belongs_to_the_car_that_sent_its_wifi_details() {
        let mut cars = Cars::new([A, B], false).unwrap();
        assert_eq!(cars.prompted(), [A, B]);
        cars.link_opened(B);
        cars.wifi(B);
        assert_eq!(cars.owner(), Some(B));
        cars.link_ended(B);
        assert_eq!(
            cars.iap2_request(A),
            LinkDecision::Refuse(LinkRefusal::Taken(B))
        );
        assert_eq!(cars.iap2_request(B), LinkDecision::Accept);
        assert_eq!(cars.prompted(), [B]);
        // Later details from it change nothing.
        cars.wifi(A);
        assert_eq!(cars.owner(), Some(B));
    }

    #[test]
    fn the_reconnect_prompt_waits_then_backs_off() {
        let t0 = Instant::now();
        let mut prompt = Prompt::default();
        assert!(!prompt.tick(t0, true, false));
        assert!(!prompt.tick(t0 + secs(19), true, false));
        assert!(prompt.tick(t0 + secs(20), true, false));
        assert_eq!(prompt.wait(), secs(40));
        // The wait starts again from the next connected tick.
        assert!(!prompt.tick(t0 + secs(21), true, false));
        assert!(!prompt.tick(t0 + secs(60), true, false));
        assert!(prompt.tick(t0 + secs(61), true, false));
        assert_eq!(prompt.wait(), MAX_IAP_WAIT);
        assert!(!prompt.tick(t0 + secs(62), true, false));
        assert!(prompt.tick(t0 + secs(122), true, false));
        assert_eq!(prompt.wait(), MAX_IAP_WAIT);
        prompt.link_opened();
        assert_eq!(prompt.wait(), FIRST_IAP_WAIT);
    }

    #[test]
    fn no_reconnect_prompt_while_disconnected_or_a_link_is_up() {
        let t0 = Instant::now();
        let mut prompt = Prompt::default();
        assert!(!prompt.tick(t0, true, false));
        assert!(!prompt.tick(t0 + secs(10), false, false));
        assert!(!prompt.tick(t0 + secs(11), true, false));
        assert!(!prompt.tick(t0 + secs(30), true, false));
        assert!(!prompt.tick(t0 + secs(30), true, true));
        assert!(!prompt.tick(t0 + secs(100), true, true));
        assert!(!prompt.tick(t0 + secs(101), true, false));
        assert!(prompt.tick(t0 + secs(121), true, false));
    }
}
