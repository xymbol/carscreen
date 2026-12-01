//! The timing server the receiver syncs its clock to, and the media clock
//! that timing responses and video timestamps share: timing replies on the
//! NTP era, frame timestamps on the bare clock one epoch below.

use std::net::SocketAddr;
use std::sync::OnceLock;
use std::time::Instant;

use anyhow::{Result, bail};
use tokio::net::UdpSocket;
use tracing::{debug, info, warn};

pub const PACKET_LEN: usize = 32;
const VERSION_BYTE: u8 = 0x80;
const REQUEST: u8 = 0xd2;
const RESPONSE: u8 = 0xd3;
const LENGTH_WORDS: u16 = 7;
const NTP_UNIX_OFFSET_SECS: u64 = 2_208_988_800;
const NANOS_PER_SEC: i128 = 1_000_000_000;

/// Builds the answer to a timing request: t1 is the request's t3, t2 and t3
/// are `now` (NTP format).
pub fn timing_response(request: &[u8], now: u64) -> Result<[u8; PACKET_LEN]> {
    if request.len() != PACKET_LEN {
        bail!("timing request is {} bytes, expected 32", request.len());
    }
    if request[0] != VERSION_BYTE || request[1] != REQUEST {
        bail!(
            "not a timing request: {:02x} {:02x}",
            request[0],
            request[1]
        );
    }
    if u16::from_be_bytes([request[2], request[3]]) != LENGTH_WORDS {
        bail!("timing request has a wrong length field");
    }
    let mut out = [0u8; PACKET_LEN];
    out[0] = VERSION_BYTE;
    out[1] = RESPONSE;
    out[2..4].copy_from_slice(&LENGTH_WORDS.to_be_bytes());
    out[8..16].copy_from_slice(&request[24..32]);
    out[16..24].copy_from_slice(&now.to_be_bytes());
    out[24..32].copy_from_slice(&now.to_be_bytes());
    Ok(out)
}

/// Nanoseconds since 1900 as an NTP timestamp: seconds (mod 2^32) in the
/// upper 32 bits, the fraction of a second in the lower 32.
pub fn ntp_from_nanos(nanos: i128) -> Result<u64> {
    if nanos < 0 {
        bail!("negative time");
    }
    let secs = (nanos / NANOS_PER_SEC) as u64 & 0xffff_ffff;
    let fraction = ((nanos % NANOS_PER_SEC) << 32) / NANOS_PER_SEC;
    Ok((secs << 32) | fraction as u64)
}

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// The two encodings of the media clock (libs/session "Timing").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaTimes {
    /// Frame timestamps: the bare clock.
    pub frame: u64,
    /// Timing replies: the clock moved to the NTP era, one epoch above.
    pub timing: u64,
}

/// Both encodings of a media clock reading in nanoseconds.
pub fn media_times(nanos: i128) -> Result<MediaTimes> {
    Ok(MediaTimes {
        frame: ntp_from_nanos(nanos)?,
        timing: ntp_from_nanos(nanos + i128::from(NTP_UNIX_OFFSET_SECS) * NANOS_PER_SEC)?,
    })
}

/// The media clock now: monotonic time since the process started.
pub fn media_now() -> MediaTimes {
    media_times(start().elapsed().as_nanos() as i128).expect("positive")
}

/// The media clock now as a frame timestamp (`params[0]` of screen frames).
pub fn frame_clock() -> u64 {
    media_now().frame
}

/// The media clock now as timing replies carry it.
pub fn media_clock() -> u64 {
    media_now().timing
}

/// Answers every timing request on `socket` until the socket fails.
pub async fn serve(socket: UdpSocket) -> Result<()> {
    start();
    let mut buf = [0u8; 256];
    let mut answered: u64 = 0;
    loop {
        let (len, from): (usize, SocketAddr) = socket.recv_from(&mut buf).await?;
        match timing_response(&buf[..len], media_clock()) {
            Ok(reply) => {
                socket.send_to(&reply, from).await?;
                answered += 1;
                if answered == 1 {
                    info!(%from, "timing: answered the first timing request");
                } else {
                    debug!(%from, answered, "timing: answered a request");
                }
            }
            Err(e) => warn!(%from, len, "timing: ignored a packet: {e}"),
        }
    }
}
