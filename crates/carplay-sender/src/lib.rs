//! A phone-side CarPlay screen sender, as described in `libs/session/SPEC.md`:
//! pairing, setup, the events channel, timing, modes, video, media audio,
//! the iAP2 tunnel and touch. Byte formats
//! come from the `airplay` crate.

pub mod app_events;
pub mod audio;
pub mod ctrl;
pub mod modes;
pub mod pairing;
pub mod plists;
pub mod rtsp;
pub mod session;
pub mod srp;
pub mod stats;
pub mod timing;
pub mod touch;
pub mod tunnel;
pub mod video;

pub use carplay_bluetooth::Order;
pub use session::{Options, default_state_dir, run};
pub use srp::{SrpClient, srp_client};
pub use timing::{MediaTimes, media_times, ntp_from_nanos, timing_response};
