//! Reading an Annex B stream from an encoder command and packing it into
//! screen stream frames.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use airplay::{
    FIRST_FRAME_MARKER, Opcode, ScreenHeader, encode_f32_pair, flags, join_avcc, seal_screen_frame,
    split_annexb,
};
use anyhow::{Context, Result, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

use crate::stats::Recorder;
use crate::timing::frame_clock;

const NAL_IDR: u8 = 5;
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
const NAL_AUD: u8 = 9;
const KEEP_ALIVE_AFTER: Duration = Duration::from_secs(1);
/// Config frame flags: respect timestamps, encrypted, bit 4, no display sleep (libs/session 0.2.0).
pub const CONFIG_FLAGS: u16 =
    flags::RESPECT_TIMESTAMPS | flags::ENCRYPTED | flags::CONFIG_UNKNOWN | flags::NO_DISPLAY_SLEEP;
/// The 0.1.1 flags, without "respect timestamps": the fallback if a head unit stutters with
/// `CONFIG_FLAGS`.
pub const CONFIG_FLAGS_NO_TIMESTAMPS: u16 =
    flags::ENCRYPTED | flags::CONFIG_UNKNOWN | flags::NO_DISPLAY_SLEEP;

fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |b| b & 0x1f)
}

/// Cuts an Annex B byte stream into access units, each starting at an
/// access unit delimiter. An access unit is complete when the next
/// delimiter arrives (or the stream ends).
#[derive(Default)]
pub struct AuSplitter {
    buf: Vec<u8>,
    /// Where scanning for the next delimiter resumes.
    scan: usize,
}

impl AuSplitter {
    fn next_delimiter(&self, from: usize) -> Option<usize> {
        let buf = &self.buf;
        (from..buf.len().saturating_sub(3)).find(|&i| {
            buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1 && buf[i + 3] & 0x1f == NAL_AUD
        })
    }

    /// Adds bytes and returns every access unit they complete.
    pub fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            match self.next_delimiter(self.scan) {
                // Only zeros before it: this delimiter begins the current unit.
                Some(pos) if self.buf[..pos].iter().all(|&b| b == 0) => self.scan = pos + 1,
                Some(pos) => {
                    out.push(self.buf.drain(..pos).collect());
                    self.scan = 1;
                }
                None => {
                    self.scan = self.scan.max(self.buf.len().saturating_sub(3));
                    break;
                }
            }
        }
        out
    }

    /// The last, unterminated unit.
    pub fn finish(&mut self) -> Option<Vec<u8>> {
        self.scan = 0;
        if self.buf.iter().all(|&b| b == 0) {
            self.buf.clear();
        }
        (!self.buf.is_empty()).then(|| std::mem::take(&mut self.buf))
    }
}

/// SPS and PPS units.
type ParameterSets = (Vec<Vec<u8>>, Vec<Vec<u8>>);

/// Turns access units into screen frames (header and payload), sending a
/// config frame whenever the parameter sets change.
pub struct Packer {
    config_flags: u16,
    width: f32,
    height: f32,
    sps: Vec<Vec<u8>>,
    pps: Vec<Vec<u8>>,
    config_sent: Option<ParameterSets>,
    seen_idr: bool,
    mark_next: bool,
}

impl Packer {
    pub fn new(width: u32, height: u32) -> Self {
        Self::with_flags(width, height, CONFIG_FLAGS)
    }

    pub fn with_flags(width: u32, height: u32, config_flags: u16) -> Self {
        Self {
            config_flags,
            width: width as f32,
            height: height as f32,
            sps: Vec::new(),
            pps: Vec::new(),
            config_sent: None,
            seen_idr: false,
            mark_next: false,
        }
    }

    /// Drop everything up to the next IDR, and resend the config with it.
    pub fn resync(&mut self) {
        self.seen_idr = false;
        self.config_sent = None;
    }

    pub fn pack(&mut self, unit: &[u8], clock: u64) -> Result<Vec<(ScreenHeader, Vec<u8>)>> {
        let mut nals = Vec::new();
        let (mut sps, mut pps) = (Vec::new(), Vec::new());
        let mut has_idr = false;
        // A head unit judges a frame by its first NAL unit, so a key frame must open on the IDR
        // slice: video frames carry coded slices (types 1 to 5) only, and the parameter sets go
        // in the config frame (2026-11-22, Peugeot: with SPS/PPS in front of the IDR it asked
        // for a key frame every 3 s and stayed black). CARPLAY_KEEP_PARAMS keeps them in-band
        // for the test head unit, whose recording does not decode without them.
        let keep_params = std::env::var_os("CARPLAY_KEEP_PARAMS").is_some();
        for nal in split_annexb(unit)? {
            match nal_type(nal) {
                NAL_SPS => {
                    sps.push(nal.to_vec());
                    if keep_params {
                        nals.push(nal);
                    }
                }
                NAL_PPS => {
                    pps.push(nal.to_vec());
                    if keep_params {
                        nals.push(nal);
                    }
                }
                t @ 1..=5 => {
                    has_idr |= t == NAL_IDR;
                    nals.push(nal);
                }
                _ => {}
            }
        }
        if !sps.is_empty() {
            self.sps = sps;
        }
        if !pps.is_empty() {
            self.pps = pps;
        }
        if !self.seen_idr && !has_idr {
            return Ok(Vec::new());
        }
        let mut frames = Vec::new();
        let current = (self.sps.clone(), self.pps.clone());
        if self.config_sent.as_ref() != Some(&current) {
            if self.sps.is_empty() || self.pps.is_empty() {
                bail!("an IDR arrived before any SPS and PPS");
            }
            let size = encode_f32_pair(self.width, self.height);
            let zero = encode_f32_pair(0.0, 0.0);
            let header = ScreenHeader {
                flags: self.config_flags,
                ..ScreenHeader::new(Opcode::VideoConfig)
            }
            .with_params(&[
                clock.to_le_bytes(),
                size,
                [0; 8],
                zero,
                size,
                zero,
                size,
            ])?;
            frames.push((header, airplay::avc_config(&self.sps, &self.pps)?));
            self.config_sent = Some(current);
            self.mark_next = true;
        }
        self.seen_idr = true;
        if nals.is_empty() {
            return Ok(frames);
        }
        let header = ScreenHeader {
            marker: if self.mark_next {
                FIRST_FRAME_MARKER
            } else {
                0
            },
            ..ScreenHeader::new(Opcode::VideoFrame)
        }
        .with_params(&[clock.to_le_bytes()])?;
        self.mark_next = false;
        frames.push((header, join_avcc(&nals)?));
        Ok(frames)
    }
}

/// The encoder command, in its own process group so the whole pipeline goes
/// when the sender does.
pub struct Encoder {
    child: Child,
}

impl Encoder {
    pub fn spawn(command: &str) -> Result<Self> {
        let child = Command::new("sh")
            .arg("-c")
            .arg(command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .context("starting the video command")?;
        info!(pid = child.id(), "video: started {command:?}");
        Ok(Self { child })
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if let Some(pid) = self.child.id() {
            // SAFETY: plain syscall; the group id is the child's pid.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGTERM);
            }
        }
    }
}

/// What to stream and how.
pub struct StreamOptions {
    /// Shell command printing Annex B H.264.
    pub command: String,
    pub width: u32,
    pub height: u32,
    pub config_flags: u16,
    /// Per-second stats, as JSON lines (see `stats`).
    pub stats_file: Option<PathBuf>,
}

/// Pausing and resuming the screen connection while the encoder keeps running (libs/session
/// "Answering changeModes", the `CARPLAY_SCREEN_SUSPEND` field experiment).
pub enum ScreenControl {
    /// Close the connection and drop every frame until `Resume`; `closed` fires once the
    /// socket is gone.
    Suspend { closed: oneshot::Sender<()> },
    /// Stream to a new connection with its own key: counter from 0, then a config frame and a
    /// key frame first.
    Resume { screen: TcpStream, key: [u8; 32] },
}

/// Streams the command's video to the screen connection until either ends.
pub async fn stream(
    screen: TcpStream,
    key: [u8; 32],
    options: StreamOptions,
    force_key_frame: Arc<AtomicBool>,
    mut control: mpsc::UnboundedReceiver<ScreenControl>,
) -> Result<()> {
    let StreamOptions {
        command,
        width,
        height,
        config_flags,
        stats_file,
    } = options;
    let mut stats = Recorder::open(stats_file.as_deref())?;
    let mut encoder = Encoder::spawn(&command)?;
    let mut stdout = encoder.child.stdout.take().context("no stdout")?;
    let mut splitter = AuSplitter::default();
    let mut packer = Packer::with_flags(width, height, config_flags);
    let mut screen = Some(screen);
    let mut key = key;
    let mut control_open = true;
    // Access units dropped while suspended; `Some` from a resume until its first video frame.
    let mut dropped: u64 = 0;
    let mut resumed: Option<u64> = None;
    let mut counter = 0u64;
    let mut chunk = vec![0u8; 256 * 1024];
    let mut last_sent = tokio::time::Instant::now();
    let mut video_frames: u64 = 0;
    let mut configs: u64 = 0;
    loop {
        let wait = KEEP_ALIVE_AFTER.saturating_sub(last_sent.elapsed());
        let read = tokio::select! {
            c = control.recv(), if control_open => {
                match c {
                    None => control_open = false,
                    Some(ScreenControl::Suspend { closed }) => {
                        // Dropping the stream closes the connection.
                        screen = None;
                        dropped = 0;
                        resumed = None;
                        let _ = closed.send(());
                        info!("video: screen connection closed; dropping frames while suspended");
                    }
                    Some(ScreenControl::Resume { screen: new, key: new_key }) => {
                        screen = Some(new);
                        key = new_key;
                        counter = 0;
                        packer.resync();
                        last_sent = tokio::time::Instant::now();
                        resumed = Some(dropped);
                        info!(dropped, "video: new screen connection; waiting for a key frame");
                    }
                }
                continue;
            }
            read = tokio::time::timeout(wait, stdout.read(&mut chunk)) => read,
        };
        let units = match read {
            Err(_) => {
                let Some(socket) = screen.as_mut() else {
                    // Suspended: no connection to keep alive.
                    last_sent = tokio::time::Instant::now();
                    continue;
                };
                let sealed =
                    seal_screen_frame(&key, counter, &ScreenHeader::new(Opcode::KeepAlive), &[])?;
                let started = std::time::Instant::now();
                socket.write_all(&sealed.data).await?;
                stats.current.wrote(sealed.data.len(), started.elapsed());
                stats.current.keep_alives += 1;
                stats.tick(socket);
                last_sent = tokio::time::Instant::now();
                debug!("video: sent a keep-alive frame");
                continue;
            }
            Ok(read) => {
                let n = read.context("reading the video command")?;
                if n == 0 {
                    let rest = splitter.finish();
                    if rest.is_none() {
                        bail!("the video command ended");
                    }
                    rest.into_iter().collect()
                } else {
                    splitter.push(&chunk[..n])
                }
            }
        };
        let Some(socket) = screen.as_mut() else {
            dropped += units.len() as u64;
            continue;
        };
        for unit in units {
            if force_key_frame.swap(false, Ordering::Relaxed) {
                info!("video: receiver asked for a key frame; resyncing at the next IDR");
                stats.current.key_frame_requests += 1;
                packer.resync();
            }
            let is_key_frame = split_annexb(&unit)
                .map(|nals| nals.iter().any(|nal| nal_type(nal) == NAL_IDR))
                .unwrap_or(false);
            let frames = match packer.pack(&unit, frame_clock()) {
                Ok(frames) => frames,
                Err(e) => {
                    warn!("video: dropped an access unit: {e:#}");
                    continue;
                }
            };
            for (header, payload) in frames {
                let is_config = header.opcode == Opcode::VideoConfig;
                let sealed = seal_screen_frame(&key, counter, &header, &payload)?;
                counter = sealed.counter;
                let started = std::time::Instant::now();
                socket
                    .write_all(&sealed.data)
                    .await
                    .context("writing to the screen stream")?;
                stats.current.wrote(sealed.data.len(), started.elapsed());
                last_sent = tokio::time::Instant::now();
                if is_config {
                    stats.current.configs += 1;
                    configs += 1;
                    info!(
                        bytes = payload.len(),
                        flags = format_args!("{config_flags:#06x}"),
                        "video: sent config frame {configs} ({width}x{height})"
                    );
                } else {
                    stats.current.frames += 1;
                    if is_key_frame {
                        stats.current.key_frames += 1;
                    }
                    video_frames += 1;
                    if let Some(dropped) = resumed.take() {
                        info!(dropped, "screen: streaming again");
                    }
                    if video_frames == 1 || video_frames.is_multiple_of(300) {
                        info!(
                            frames = video_frames,
                            bytes = payload.len(),
                            "video: streaming"
                        );
                    }
                }
            }
        }
        stats.tick(socket);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airplay::split_avcc;

    const AUD: &[u8] = &[0, 0, 0, 1, 0x09, 0xf0];
    const SPS: &[u8] = &[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1e, 0xaa];
    const PPS: &[u8] = &[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80];
    const IDR: &[u8] = &[0, 0, 1, 0x65, 0x88, 0x84];
    const SLICE: &[u8] = &[0, 0, 1, 0x41, 0x9a, 0x02];

    fn unit(parts: &[&[u8]]) -> Vec<u8> {
        parts.concat()
    }

    #[test]
    fn splits_on_delimiters_across_reads() {
        let stream = [
            unit(&[AUD, SPS, PPS, IDR]),
            unit(&[AUD, SLICE]),
            unit(&[AUD, SLICE]),
        ]
        .concat();
        let mut splitter = AuSplitter::default();
        let mut units = Vec::new();
        for byte in &stream {
            units.extend(splitter.push(std::slice::from_ref(byte)));
        }
        units.extend(splitter.finish());
        assert_eq!(units.len(), 3);
        assert_eq!(units.concat(), stream);
        assert_eq!(
            split_annexb(&units[1]).unwrap(),
            vec![&[0x09, 0xf0][..], &[0x41, 0x9a, 0x02][..]]
        );
    }

    #[test]
    fn packs_config_then_marked_frame() {
        let mut packer = Packer::new(800, 480);
        assert!(packer.pack(&unit(&[AUD, SLICE]), 1).unwrap().is_empty());
        let frames = packer.pack(&unit(&[AUD, SPS, PPS, IDR]), 2).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].0.opcode, Opcode::VideoConfig);
        assert_eq!(frames[0].0.flags, 0x0116);
        assert_eq!(frames[0].0.params[0], 2u64.to_le_bytes());
        assert_eq!(frames[0].0.params[1], encode_f32_pair(800.0, 480.0));
        assert_eq!(frames[0].0.params[3], encode_f32_pair(0.0, 0.0));
        assert_eq!(frames[0].0.params[6], encode_f32_pair(800.0, 480.0));
        assert_eq!(frames[1].0.opcode, Opcode::VideoFrame);
        assert_eq!(frames[1].0.marker, FIRST_FRAME_MARKER);
        // The key frame opens on the IDR slice; parameter sets travel in the config frame.
        assert_eq!(split_avcc(&frames[1].1).unwrap(), vec![&IDR[3..]]);

        let frames = packer.pack(&unit(&[AUD, SLICE]), 3).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].0.marker, 0);

        // Same parameter sets again: no new config.
        let frames = packer.pack(&unit(&[AUD, SPS, PPS, IDR]), 4).unwrap();
        assert_eq!(frames.len(), 1);

        let mut fallback = Packer::with_flags(800, 480, CONFIG_FLAGS_NO_TIMESTAMPS);
        let frames = fallback.pack(&unit(&[AUD, SPS, PPS, IDR]), 5).unwrap();
        assert_eq!(frames[0].0.flags, 0x0114);
    }
}
