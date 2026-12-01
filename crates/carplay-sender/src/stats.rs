//! Per-second sender measurements for comparing runs and cars: frames and bytes sent, how long
//! writes to the screen connection wait, and the kernel's view of that TCP connection. One JSON
//! object per line, times in seconds since the Unix epoch.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

pub const EVERY: Duration = Duration::from_secs(1);

/// The kernel's TCP counters for one connection.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TcpSample {
    pub rtt_us: u32,
    pub rttvar_us: u32,
    pub cwnd: u32,
    pub unacked: u32,
    pub total_retrans: u32,
    /// Bytes queued in the socket: not yet sent plus sent but not acknowledged.
    pub outq: u32,
}

pub fn tcp_sample(socket: &impl AsRawFd) -> Option<TcpSample> {
    let fd = socket.as_raw_fd();
    // SAFETY: plain getsockopt and ioctl on a socket we own, into correctly sized buffers.
    unsafe {
        let mut info: libc::tcp_info = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::tcp_info>() as libc::socklen_t;
        if libc::getsockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            (&mut info as *mut libc::tcp_info).cast(),
            &mut len,
        ) != 0
        {
            return None;
        }
        let mut outq: libc::c_int = 0;
        if libc::ioctl(fd, libc::TIOCOUTQ, &mut outq) != 0 {
            outq = 0;
        }
        Some(TcpSample {
            rtt_us: info.tcpi_rtt,
            rttvar_us: info.tcpi_rttvar,
            cwnd: info.tcpi_snd_cwnd,
            unacked: info.tcpi_unacked,
            total_retrans: info.tcpi_total_retrans,
            outq: outq.max(0) as u32,
        })
    }
}

/// Counters for one interval of the video stream.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct VideoInterval {
    pub frames: u64,
    pub key_frames: u64,
    pub configs: u64,
    pub keep_alives: u64,
    pub bytes: u64,
    pub write_us_total: u64,
    pub write_us_max: u64,
    pub key_frame_requests: u64,
}

impl VideoInterval {
    pub fn wrote(&mut self, bytes: usize, took: Duration) {
        let us = took.as_micros() as u64;
        self.bytes += bytes as u64;
        self.write_us_total += us;
        self.write_us_max = self.write_us_max.max(us);
    }

    /// One JSON line for this interval.
    pub fn line(&self, t: f64, seconds: f64, tcp: Option<TcpSample>) -> String {
        let mut s = format!(
            "{{\"t\":{t:.3},\"kind\":\"video\",\"seconds\":{seconds:.3},\"frames\":{},\
             \"key_frames\":{},\"configs\":{},\"keep_alives\":{},\"bytes\":{},\
             \"write_us_total\":{},\"write_us_max\":{},\"key_frame_requests\":{}",
            self.frames,
            self.key_frames,
            self.configs,
            self.keep_alives,
            self.bytes,
            self.write_us_total,
            self.write_us_max,
            self.key_frame_requests,
        );
        if let Some(tcp) = tcp {
            s += &format!(
                ",\"rtt_us\":{},\"rttvar_us\":{},\"cwnd\":{},\"unacked\":{},\
                 \"total_retrans\":{},\"outq\":{}",
                tcp.rtt_us, tcp.rttvar_us, tcp.cwnd, tcp.unacked, tcp.total_retrans, tcp.outq
            );
        }
        s.push('}');
        s
    }
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Appends interval lines to a file; does nothing without one.
pub struct Recorder {
    file: Option<File>,
    started: Instant,
    pub current: VideoInterval,
}

impl Recorder {
    pub fn open(path: Option<&Path>) -> Result<Self> {
        let file = match path {
            Some(path) => Some(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .with_context(|| format!("opening the stats file {}", path.display()))?,
            ),
            None => None,
        };
        Ok(Self {
            file,
            started: Instant::now(),
            current: VideoInterval::default(),
        })
    }

    /// Writes and resets the interval once `EVERY` has passed.
    pub fn tick(&mut self, socket: &impl AsRawFd) {
        let elapsed = self.started.elapsed();
        if elapsed < EVERY {
            return;
        }
        let tcp = tcp_sample(socket);
        crate::app_events::link(
            self.current.frames,
            self.current.bytes,
            elapsed.as_secs_f64(),
            tcp.map(|t| t.rtt_us),
        );
        if let Some(file) = self.file.as_mut() {
            let line = self.current.line(now(), elapsed.as_secs_f64(), tcp);
            // Stats are best effort; a full disk must not end the session.
            let _ = writeln!(file, "{line}");
        }
        self.current = VideoInterval::default();
        self.started = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_line_is_json_with_tcp_fields() {
        let mut v = VideoInterval {
            frames: 30,
            key_frames: 1,
            ..Default::default()
        };
        v.wrote(1000, Duration::from_micros(250));
        v.wrote(500, Duration::from_micros(750));
        let tcp = TcpSample {
            rtt_us: 4000,
            outq: 12,
            ..Default::default()
        };
        let line = v.line(1.5, 1.0, Some(tcp));
        assert_eq!(
            line,
            "{\"t\":1.500,\"kind\":\"video\",\"seconds\":1.000,\"frames\":30,\"key_frames\":1,\
             \"configs\":0,\"keep_alives\":0,\"bytes\":1500,\"write_us_total\":1000,\
             \"write_us_max\":750,\"key_frame_requests\":0,\"rtt_us\":4000,\"rttvar_us\":0,\
             \"cwnd\":0,\"unacked\":0,\"total_retrans\":0,\"outq\":12}"
        );
        assert!(!v.line(0.0, 1.0, None).contains("rtt_us"));
    }

    #[test]
    fn tcp_sample_reads_a_connected_socket() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let sample = tcp_sample(&client).expect("TCP_INFO on a connected socket");
        assert!(sample.cwnd > 0);
    }
}
