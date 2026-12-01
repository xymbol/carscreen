//! Media audio inside the session (libs/session "Audio"): the format choice
//! from `/info`, the audio SETUP, and sending PCM from a command as sealed
//! RTP packets, paced in real time, with silence while the source is quiet.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airplay::{RtpHeader, seal_audio_packet};
use anyhow::{Context, Result, bail};
use plist::Value;
use tokio::io::AsyncReadExt;
use tokio::net::UdpSocket;
use tokio::process::{Child, Command};
use tokio::time::Instant;
use tracing::{debug, info, warn};

use crate::plists::{as_int, dict, get_int, get_str, int};

pub const MAIN_AUDIO_STREAM: i64 = 100;
pub const MEDIA: &str = "media";
/// PCM 48 kHz 16-bit stereo, libs/airplay "Audio formats" bit 15.
pub const PCM_48K_STEREO: u64 = 1 << 15;
pub const LATENCY_MS: i64 = 75;
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Frames (samples per channel) in each packet.
pub const FRAMES_PER_PACKET: u32 = 352;
pub const PAYLOAD_BYTES: usize = FRAMES_PER_PACKET as usize * CHANNELS * 2;
/// What the sender asks for, in order of preference.
pub const SUPPORTED: [u64; 1] = [PCM_48K_STEREO];

/// Buffered source audio before real samples start after an underrun:
/// three packets, about 22 ms. (spec choice: a small jitter buffer so a
/// source that delivers in bursts does not alternate sound and silence)
const PRIME_BYTES: usize = 3 * PAYLOAD_BYTES;
/// Most source audio kept; older bytes are dropped so latency stays bounded.
/// (spec choice: 200 ms)
const MAX_BUFFER_BYTES: usize = SAMPLE_RATE as usize / 5 * CHANNELS * 2;

/// The first `audio_formats` entry with `type` and `audioType` both
/// matching, and the first bit of `supported` set in its
/// `audioOutputFormats`.
pub fn choose_audio_format(
    audio_formats: &[Value],
    audio_type: &str,
    stream_type: i64,
    supported: &[u64],
) -> Option<u64> {
    let entry = audio_formats
        .iter()
        .filter_map(Value::as_dictionary)
        .find(|e| {
            get_int(e, "type") == Some(stream_type) && get_str(e, "audioType") == Some(audio_type)
        })?;
    let mask = entry.get("audioOutputFormats").and_then(|v| match v {
        Value::Integer(i) => i.as_unsigned(),
        other => as_int(other).and_then(|n| u64::try_from(n).ok()),
    })?;
    supported.iter().copied().find(|bit| mask & bit != 0)
}

/// What goes into the audio SETUP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSetup {
    pub stream_connection_id: i64,
    pub audio_format: u64,
    pub control_port: u16,
    pub latency_ms: i64,
    pub stream_type: i64,
    pub audio_type: String,
    /// Samples per frame; left out unless a head unit refuses without it.
    pub spf: Option<i64>,
}

impl AudioSetup {
    pub fn media(stream_connection_id: i64, audio_format: u64, control_port: u16) -> Self {
        Self {
            stream_connection_id,
            audio_format,
            control_port,
            latency_ms: LATENCY_MS,
            stream_type: MAIN_AUDIO_STREAM,
            audio_type: MEDIA.into(),
            spf: None,
        }
    }

    /// The SETUP plist.
    pub fn request(&self) -> Result<Value> {
        if self.stream_connection_id < 1 {
            bail!(
                "stream connection id {} is out of range",
                self.stream_connection_id
            );
        }
        if self.audio_format.count_ones() != 1 {
            bail!("audio format {:#x} is not one bit", self.audio_format);
        }
        if self.control_port == 0 {
            bail!("control port 0");
        }
        let format = i64::try_from(self.audio_format).context("audio format")?;
        let mut stream = dict([
            ("type", int(self.stream_type)),
            ("streamConnectionID", int(self.stream_connection_id)),
            ("audioType", Value::String(self.audio_type.clone())),
            ("audioFormat", int(format)),
            ("audioLatencyMs", int(self.latency_ms)),
            ("controlPort", int(i64::from(self.control_port))),
            ("input", Value::Boolean(false)),
            ("supportsHighAccuracyTimestamps", Value::Boolean(true)),
            ("supportsRTPPacketRedundancy", Value::Boolean(false)),
        ]);
        if let (Some(spf), Value::Dictionary(d)) = (self.spf, &mut stream) {
            d.insert("spf".into(), int(spf));
        }
        Ok(dict([("streams", Value::Array(vec![stream]))]))
    }
}

/// The TEARDOWN body for the media audio stream.
pub fn teardown_request() -> Value {
    dict([(
        "streams",
        Value::Array(vec![dict([("type", int(MAIN_AUDIO_STREAM))])]),
    )])
}

/// Source PCM, little-endian, waiting to be sent.
#[derive(Default)]
pub struct PcmBuffer {
    bytes: VecDeque<u8>,
    primed: bool,
    dropped: u64,
}

impl PcmBuffer {
    pub fn push(&mut self, data: &[u8]) {
        self.bytes.extend(data);
        if self.bytes.len() > MAX_BUFFER_BYTES {
            // Keep whole frames: drop a multiple of 4 bytes down to the prime level.
            let mut excess = self.bytes.len() - PRIME_BYTES;
            excess -= excess % (CHANNELS * 2);
            self.bytes.drain(..excess);
            self.dropped += excess as u64;
        }
    }

    pub fn clear(&mut self) {
        self.bytes.clear();
        self.primed = false;
    }

    /// The next payload: 352 frames swapped to big-endian, or silence while
    /// the source has not delivered enough.
    pub fn next_payload(&mut self) -> (Vec<u8>, bool) {
        if !self.primed && self.bytes.len() >= PRIME_BYTES {
            self.primed = true;
        }
        if !self.primed || self.bytes.len() < PAYLOAD_BYTES {
            self.primed = false;
            return (vec![0; PAYLOAD_BYTES], false);
        }
        let mut payload: Vec<u8> = self.bytes.drain(..PAYLOAD_BYTES).collect();
        for sample in payload.as_chunks_mut::<2>().0 {
            sample.swap(0, 1);
        }
        (payload, true)
    }
}

/// The audio command, in its own process group, feeding a shared buffer.
pub struct AudioSource {
    child: Child,
    pub buffer: Arc<Mutex<PcmBuffer>>,
    reader: tokio::task::JoinHandle<()>,
}

impl AudioSource {
    pub fn spawn(command: &str) -> Result<Self> {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .process_group(0)
            // No kill_on_drop: its SIGKILL would follow our SIGTERM at once (see Drop), and
            // the command would never undo what it set up (car-audio.sh's default output).
            .spawn()
            .context("starting the audio command")?;
        info!(pid = child.id(), "audio: started {command:?}");
        let mut stdout = child.stdout.take().context("no stdout")?;
        let buffer = Arc::new(Mutex::new(PcmBuffer::default()));
        let shared = buffer.clone();
        let reader = tokio::spawn(async move {
            let mut chunk = vec![0u8; 16 * 1024];
            let mut total: u64 = 0;
            loop {
                match stdout.read(&mut chunk).await {
                    Ok(0) => {
                        warn!(total, "audio: the audio command ended; sending silence");
                        break;
                    }
                    Ok(n) => {
                        if total == 0 {
                            info!("audio: first PCM from the audio command");
                        }
                        total += n as u64;
                        shared.lock().expect("pcm lock").push(&chunk[..n]);
                    }
                    Err(e) => {
                        warn!("audio: reading the audio command: {e}");
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            buffer,
            reader,
        })
    }
}

impl Drop for AudioSource {
    fn drop(&mut self) {
        self.reader.abort();
        if let Some(pid) = self.child.id() {
            // SAFETY: plain syscall; the group id is the child's pid.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGTERM);
            }
        }
    }
}

/// When packet `k` leaves, counted from the stream's start.
pub fn packet_offset(k: u64) -> Duration {
    let nanos =
        u128::from(k) * u128::from(FRAMES_PER_PACKET) * 1_000_000_000 / u128::from(SAMPLE_RATE);
    Duration::from_nanos(nanos as u64)
}

/// The RTP header of packet `k`.
pub fn packet_header(k: u64) -> RtpHeader {
    RtpHeader {
        payload_type: MAIN_AUDIO_STREAM as u8,
        marker: false,
        seq: k as u16,
        timestamp: (k.wrapping_mul(u64::from(FRAMES_PER_PACKET))) as u32,
        ssrc: 0,
    }
}

/// Sends packets to `to` until aborted: packet `k` at start + k * 352 / 48000 s.
pub async fn send_packets(
    socket: UdpSocket,
    control: UdpSocket,
    to: SocketAddr,
    key: [u8; 32],
    buffer: Arc<Mutex<PcmBuffer>>,
) -> Result<()> {
    // Whatever arrives on the control port is read and dropped.
    let drain = tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok((n, from)) = control.recv_from(&mut buf).await {
            debug!(n, %from, "audio: dropped a control port packet");
        }
    });
    buffer.lock().expect("pcm lock").clear();
    let start = Instant::now();
    let mut counter = 0u64;
    let (mut real, mut silent) = (0u64, 0u64);
    let mut was_real = false;
    let result: Result<()> = async {
        for k in 0u64.. {
            tokio::time::sleep_until(start + packet_offset(k)).await;
            let (payload, is_real) = buffer.lock().expect("pcm lock").next_payload();
            let sealed = seal_audio_packet(&key, counter, &packet_header(k), &payload)?;
            counter = sealed.counter;
            socket
                .send_to(&sealed.data, to)
                .await
                .context("sending an audio packet")?;
            if is_real {
                real += 1;
            } else {
                silent += 1;
            }
            if k == 0 {
                info!(%to, bytes = sealed.data.len(), "audio: first packet sent");
            }
            if is_real != was_real {
                info!(
                    packet = k,
                    real,
                    silent,
                    "audio: {}",
                    if is_real { "sound" } else { "silence" }
                );
                was_real = is_real;
            }
            if k > 0 && k.is_multiple_of(48_000 / 352 * 30) {
                let dropped = buffer.lock().expect("pcm lock").dropped;
                debug!(packet = k, real, silent, dropped, "audio: streaming");
            }
        }
        Ok(())
    }
    .await;
    drain.abort();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_to_big_endian_after_priming() {
        let mut buffer = PcmBuffer::default();
        buffer.push(&[1, 2, 3, 4]);
        assert_eq!(buffer.next_payload(), (vec![0; PAYLOAD_BYTES], false));
        let source: Vec<u8> = (0..PRIME_BYTES).map(|i| i as u8).collect();
        buffer.push(&source[4..]);
        let (payload, real) = buffer.next_payload();
        assert!(real);
        assert_eq!(&payload[..4], &[2, 1, 4, 3]);
        assert_eq!(payload.len(), PAYLOAD_BYTES);
    }

    #[test]
    fn bounds_the_buffer() {
        let mut buffer = PcmBuffer::default();
        buffer.push(&vec![0; MAX_BUFFER_BYTES + 4000]);
        assert_eq!(buffer.bytes.len(), PRIME_BYTES);
    }

    #[test]
    fn packet_timing_and_header() {
        assert_eq!(packet_offset(0), Duration::ZERO);
        assert_eq!(packet_offset(375), Duration::from_millis(2750));
        let h = packet_header(65_537);
        assert_eq!(h.seq, 1);
        assert_eq!(h.timestamp, (65_537u64 * 352) as u32);
        assert_eq!(h.payload_type, 100);
    }

    #[tokio::test]
    async fn sends_sealed_packets_with_source_audio() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let to = receiver.local_addr().unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let control = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let key = [7u8; 32];
        let buffer = Arc::new(Mutex::new(PcmBuffer::default()));
        let task = tokio::spawn(send_packets(socket, control, to, key, buffer.clone()));
        let mut datagram = [0u8; 2048];
        let n = receiver.recv(&mut datagram).await.unwrap();
        assert_eq!(n, 1444);
        let first = airplay::open_audio_packet(&key, &datagram[..n]).unwrap();
        assert_eq!(
            (first.counter, first.header.seq, first.header.timestamp),
            (0, 0, 0)
        );
        assert_eq!(first.payload, vec![0; PAYLOAD_BYTES]);
        buffer
            .lock()
            .unwrap()
            .push(&[0x34, 0x12].repeat(PRIME_BYTES / 2));
        let opened = loop {
            let n = receiver.recv(&mut datagram).await.unwrap();
            let opened = airplay::open_audio_packet(&key, &datagram[..n]).unwrap();
            assert_eq!(opened.header.timestamp, u32::from(opened.header.seq) * 352);
            if opened.payload[0] != 0 {
                break opened;
            }
        };
        assert_eq!(&opened.payload[..2], &[0x12, 0x34]);
        task.abort();
    }
}
