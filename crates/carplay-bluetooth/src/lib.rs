//! The Bluetooth side of a phone-side CarPlay sender: the laptop presents
//! itself to a car as a CarPlay phone and runs the iAP2 exchange until the
//! car hands over its Wi-Fi details.
//!
//! Written clean room from `libs/bluetooth/SPEC.md` and `libs/iap2/SPEC.md`,
//! on top of the `iap2` crate's byte formats.
//!
//! - [`link`]: the iAP2 link layer without I/O.
//! - [`exchange`]: identification, authentication and CarPlay start without
//!   I/O.
//! - [`order`]: the two message orders and which one to use with a car.
//! - [`cars`]: which cars car mode serves, new pairings, one link at a time.
//! - [`control`]: control lines from a FIFO or stdin.
//! - [`run_link`] and [`run_exchange`]: both over any async byte stream
//!   (RFCOMM, or the iAP2 tunnel inside the AirPlay session).
//! - `bluez` (feature `bluez`, on by default): profiles, adapter settings and pairing agent over BlueZ.

#[cfg(feature = "bluez")]
pub mod bluez;
pub mod cars;
pub mod control;
pub mod exchange;
pub mod link;
pub mod order;
mod runner;
pub mod sdp;

pub use exchange::{
    Answers, DeviceTime, Exchange, ExchangeError, ExchangeEvent, ExchangeOptions, PhoneIdentity,
    WifiDetails,
};
pub use order::{Order, OrderPolicy};
pub use runner::{RunError, run_exchange, run_link};
