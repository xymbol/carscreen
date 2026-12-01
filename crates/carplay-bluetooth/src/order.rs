//! The order of identification and authentication (libs/bluetooth "The
//! iAP2 exchange" step 3), and which one to use with a given car.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Which comes first on the control session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Order {
    /// Authentication, then identification, then CarPlay start.
    AuthFirst,
    /// Identification, then authentication, then CarPlay start.
    IdentificationFirst,
}

impl Order {
    pub const fn name(self) -> &'static str {
        match self {
            Order::AuthFirst => "auth-first",
            Order::IdentificationFirst => "identification-first",
        }
    }

    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Order::AuthFirst => Order::IdentificationFirst,
            Order::IdentificationFirst => Order::AuthFirst,
        }
    }
}

impl std::fmt::Display for Order {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an order (auth-first or identification-first)")]
pub struct UnknownOrder(String);

impl FromStr for Order {
    type Err = UnknownOrder;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auth-first" => Ok(Order::AuthFirst),
            "identification-first" => Ok(Order::IdentificationFirst),
            _ => Err(UnknownOrder(s.to_owned())),
        }
    }
}

/// Name of the file in the state directory that remembers each car's order.
pub const ORDERS_FILE: &str = "orders.json";

/// Chooses the order for each iAP2 attempt: the forced one; else the other
/// order after the car ignored the first control message; else the order
/// that last reached the Wi-Fi details with this car; else `auth-first`.
#[derive(Debug)]
pub struct OrderPolicy {
    forced: Option<Order>,
    path: Option<PathBuf>,
    remembered: BTreeMap<String, Order>,
    fallback: HashMap<String, Order>,
}

fn key(car: &str) -> String {
    car.to_ascii_uppercase()
}

impl OrderPolicy {
    /// A policy remembering orders in `state_dir/orders.json` (read now,
    /// written on success). A missing or unreadable file means no memory.
    pub fn new(state_dir: Option<&Path>, forced: Option<Order>) -> Self {
        let path = state_dir.map(|dir| dir.join(ORDERS_FILE));
        let remembered = path.as_deref().map(load).unwrap_or_default();
        Self {
            forced,
            path,
            remembered,
            fallback: HashMap::new(),
        }
    }

    /// The order to use for this car's next iAP2 attempt.
    pub fn order_for(&self, car: &str) -> Order {
        let car = key(car);
        self.forced
            .or_else(|| self.fallback.get(&car).copied())
            .or_else(|| self.remembered.get(&car).copied())
            .unwrap_or(Order::AuthFirst)
    }

    /// The car never acknowledged the first control message sent in `used`:
    /// its next attempt uses the other order. Returns that order.
    pub fn unacknowledged(&mut self, car: &str, used: Order) -> Order {
        self.fallback.insert(key(car), used.other());
        self.order_for(car)
    }

    /// An exchange in `used` reached the Wi-Fi details: remember it for the
    /// car, in memory and on disk.
    pub fn succeeded(&mut self, car: &str, used: Order) -> std::io::Result<()> {
        let car = key(car);
        self.fallback.remove(&car);
        if self.remembered.get(&car) == Some(&used) {
            return Ok(());
        }
        self.remembered.insert(car, used);
        match &self.path {
            Some(path) => save(path, &self.remembered),
            None => Ok(()),
        }
    }
}

fn load(path: &Path) -> BTreeMap<String, Order> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let raw: BTreeMap<String, String> = match serde_json::from_str(&text) {
        Ok(raw) => raw,
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "ignoring an unreadable orders file");
            return BTreeMap::new();
        }
    };
    raw.into_iter()
        .filter_map(|(car, order)| Some((key(&car), order.parse().ok()?)))
        .collect()
}

fn save(path: &Path, orders: &BTreeMap<String, Order>) -> std::io::Result<()> {
    let raw: BTreeMap<&str, &str> = orders
        .iter()
        .map(|(car, order)| (car.as_str(), order.name()))
        .collect();
    let text = serde_json::to_string_pretty(&raw).map_err(std::io::Error::other)?;
    write_private(path, format!("{text}\n").as_bytes())
}

/// Writes `data` to `path` atomically, readable only by the user, creating
/// the directory (also user-only) if needed.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// The default state directory: `$XDG_STATE_HOME/carscreen/bluetooth`,
/// or `~/.local/state/carscreen/bluetooth`.
pub fn default_state_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("carscreen").join("bluetooth"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const CAR: &str = "02:aa:bb:cc:dd:01";

    pub(crate) fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "carplay-bluetooth-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn names_round_trip() {
        for order in [Order::AuthFirst, Order::IdentificationFirst] {
            assert_eq!(order.name().parse::<Order>(), Ok(order));
        }
        assert!("auth".parse::<Order>().is_err());
    }

    #[test]
    fn starts_with_auth_first() {
        let policy = OrderPolicy::new(None, None);
        assert_eq!(policy.order_for(CAR), Order::AuthFirst);
    }

    #[test]
    fn switches_order_after_an_unacknowledged_first_message() {
        let mut policy = OrderPolicy::new(None, None);
        assert_eq!(
            policy.unacknowledged(CAR, Order::AuthFirst),
            Order::IdentificationFirst
        );
        assert_eq!(policy.order_for(CAR), Order::IdentificationFirst);
        assert_eq!(
            policy.order_for("AA:BB:CC:DD:EE:FF"),
            Order::AuthFirst,
            "other cars unaffected"
        );
        assert_eq!(
            policy.unacknowledged(CAR, Order::IdentificationFirst),
            Order::AuthFirst
        );
    }

    #[test]
    fn remembers_the_order_that_reached_the_wifi_details() {
        let dir = temp_dir("remember");
        let mut policy = OrderPolicy::new(Some(&dir), None);
        policy.unacknowledged(CAR, Order::AuthFirst);
        policy.succeeded(CAR, Order::IdentificationFirst).unwrap();
        assert_eq!(policy.order_for(CAR), Order::IdentificationFirst);

        let text = std::fs::read_to_string(dir.join(ORDERS_FILE)).unwrap();
        assert!(
            text.contains(r#""02:AA:BB:CC:DD:01": "identification-first""#),
            "{text}"
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join(ORDERS_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        // A later run starts with the remembered order.
        let later = OrderPolicy::new(Some(&dir), None);
        assert_eq!(later.order_for(CAR), Order::IdentificationFirst);
        assert_eq!(later.order_for("AA:BB:CC:DD:EE:FF"), Order::AuthFirst);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_fallback_wins_over_memory_until_the_next_success() {
        let dir = temp_dir("fallback");
        let mut policy = OrderPolicy::new(Some(&dir), None);
        policy.succeeded(CAR, Order::AuthFirst).unwrap();
        policy.unacknowledged(CAR, Order::AuthFirst);
        assert_eq!(policy.order_for(CAR), Order::IdentificationFirst);
        policy.succeeded(CAR, Order::IdentificationFirst).unwrap();
        assert_eq!(
            OrderPolicy::new(Some(&dir), None).order_for(CAR),
            Order::IdentificationFirst
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_forced_order_always_wins() {
        let dir = temp_dir("forced");
        OrderPolicy::new(Some(&dir), None)
            .succeeded(CAR, Order::AuthFirst)
            .unwrap();
        let mut policy = OrderPolicy::new(Some(&dir), Some(Order::IdentificationFirst));
        assert_eq!(policy.order_for(CAR), Order::IdentificationFirst);
        policy.unacknowledged(CAR, Order::IdentificationFirst);
        assert_eq!(policy.order_for(CAR), Order::IdentificationFirst);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_corrupt_file_means_no_memory() {
        let dir = temp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(ORDERS_FILE), "not json").unwrap();
        let policy = OrderPolicy::new(Some(&dir), None);
        assert_eq!(policy.order_for(CAR), Order::AuthFirst);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
