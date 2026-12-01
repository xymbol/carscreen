//! The control invite (libs/session "Before the session: the control invite"): advertise
//! `_carplay-ctrl._tcp` through Avahi, answer every HTTP request with 200, and report the
//! car's `GET /ctrl-int/1/connect`.

use std::net::{Ipv6Addr, SocketAddr};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpSocket;
use tokio::process::{Child, Command};
use tokio::time::{Instant, timeout};

pub const DEFAULT_PORT: u16 = 8082;
const SRCVERS: &str = "566.25.21";
const IDLE: Duration = Duration::from_secs(30);
/// Re-announcing (a field switch) only happens this long after the start.
const REANNOUNCE_WINDOW: Duration = Duration::from_secs(60);

/// What goes on the network, from the phone's Bluetooth address and the field switches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advert {
    pub name: String,
    pub port: u16,
    pub txt: Vec<String>,
    /// The `_device-info._tcp` model, unless that advert is turned off.
    pub model: Option<String>,
}

impl Advert {
    /// `env` reads a variable (the process environment in the binary).
    pub fn new(id: &str, port: u16, env: impl Fn(&str) -> Option<String>) -> Advert {
        let iphone = env("CARPLAY_CTRL_IPHONE").as_deref() == Some("1");
        let srcvers = env("CARPLAY_CTRL_SRCVERS")
            .unwrap_or_else(|| if iphone { "1005.13.1" } else { SRCVERS }.into());
        let model = env("CARPLAY_CTRL_MODEL").unwrap_or_else(|| if iphone { "V53AP" } else { "D84AP" }.into());
        let txt = if iphone {
            vec![format!("id={}", id.to_lowercase()), format!("srcvers={srcvers}")]
        } else {
            vec![format!("srcvers={srcvers}"), format!("id={}", id.to_uppercase())]
        };
        Advert {
            name: env("CARPLAY_CTRL_NAME").unwrap_or_else(|| "iPhone".into()),
            port,
            txt,
            model: (env("CARPLAY_CTRL_DEVICE_INFO").as_deref() != Some("0")).then_some(model),
        }
    }

    /// The `avahi-publish` argument lists, one per advert.
    pub fn commands(&self) -> Vec<Vec<String>> {
        let port = self.port.to_string();
        let mut out = vec![
            [vec!["-s".into(), self.name.clone(), "_carplay-ctrl._tcp".into(), port.clone()], self.txt.clone()]
                .concat(),
        ];
        if let Some(model) = &self.model {
            out.push(vec![
                "-s".into(),
                self.name.clone(),
                "_device-info._tcp".into(),
                port,
                format!("model={model}"),
            ]);
        }
        out
    }
}

/// The running `avahi-publish` processes. Each dies with this process even on a SIGKILL
/// (parent-death signal), and on drop.
struct Published(Vec<Child>);

impl Published {
    fn start(advert: &Advert) -> Result<Published> {
        let mut children = Vec::new();
        for args in advert.commands() {
            let mut cmd = Command::new("avahi-publish");
            cmd.args(&args).stdin(Stdio::null()).kill_on_drop(true);
            // SAFETY: prctl is async-signal-safe; it only sets the child's parent-death signal.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            children.push(cmd.spawn().context("starting avahi-publish (package avahi)")?);
        }
        Ok(Published(children))
    }

    async fn stop(mut self) {
        for child in &mut self.0 {
            if let Some(pid) = child.id() {
                // SAFETY: plain kill(2) on our own child.
                unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            }
        }
        for child in &mut self.0 {
            if timeout(Duration::from_secs(3), child.wait()).await.is_err() {
                let _ = child.kill().await;
            }
        }
    }
}

/// Where a request's head ends, and its `Content-Length`.
fn parse_head(buf: &[u8]) -> Option<(usize, String, usize)> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = String::from_utf8_lossy(&buf[..end - 4]);
    let mut lines = head.split("\r\n");
    let request = lines.next().unwrap_or("").to_string();
    let length = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0);
    Some((end, request, length))
}

pub fn is_invite(request: &str) -> bool {
    request.split_whitespace().nth(1).is_some_and(|path| path.starts_with("/ctrl-int/1/connect"))
}

/// Answers the requests on one connection until it closes or stays silent for 30 s. Returns
/// whether the car invited the phone.
pub async fn serve<S>(mut stream: S, peer: &str, invite_file: Option<&Path>) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut invited = false;
    loop {
        while let Some((end, request, length)) = parse_head(&buf) {
            if buf.len() < end + length {
                break;
            }
            buf.drain(..end + length);
            tracing::info!(peer, request, "ctrl: request");
            if stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.is_err() {
                return invited;
            }
            if is_invite(&request) {
                invited = true;
                tracing::info!(peer, "ctrl: invited");
                if let Some(path) = invite_file
                    && let Err(e) = std::fs::write(path, format!("{peer}\n"))
                {
                    tracing::warn!("ctrl: writing {}: {e}", path.display());
                }
            }
        }
        match timeout(IDLE, stream.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => buf.extend_from_slice(&chunk[..n]),
            Ok(Ok(_)) => {
                tracing::info!(peer, "ctrl: connection closed");
                return invited;
            }
            _ => return invited,
        }
    }
}

fn peer_text(addr: SocketAddr) -> String {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None if v6.scope_id() != 0 => format!("{}%{}", v6.ip(), v6.scope_id()),
            None => v6.ip().to_string(),
        },
        SocketAddr::V4(v4) => v4.ip().to_string(),
    }
}

pub struct Options {
    /// The phone's (the laptop's) Bluetooth address.
    pub id: String,
    pub port: u16,
    /// Where the inviting car's address is written.
    pub invite_file: Option<PathBuf>,
    /// How long to advertise.
    pub seconds: f64,
}

/// Listens, advertises, and answers until `seconds` pass or SIGTERM or SIGINT arrives; the
/// adverts are withdrawn on the way out.
pub async fn run(opts: Options) -> Result<()> {
    let advert = Advert::new(&opts.id, opts.port, |k| std::env::var(k).ok());
    let socket = TcpSocket::new_v6()?;
    let off: libc::c_int = 0;
    // SAFETY: setsockopt on a socket we own, with a pointer to a live c_int.
    let ok = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_IPV6,
            libc::IPV6_V6ONLY,
            (&off as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if ok != 0 {
        return Err(std::io::Error::last_os_error()).context("IPV6_V6ONLY");
    }
    socket.set_reuseaddr(true)?;
    socket
        .bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, opts.port)))
        .with_context(|| format!("binding port {}", opts.port))?;
    let listener = socket.listen(4)?;

    let reannounce = std::env::var("CARPLAY_CTRL_REANNOUNCE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|s| *s > 0.0)
        .map(Duration::from_secs_f64);
    let mut published = Published::start(&advert)?;
    tracing::info!(
        port = opts.port,
        name = advert.name,
        txt = advert.txt.join(" "),
        model = advert.model.as_deref().unwrap_or("(none)"),
        "ctrl: advertising _carplay-ctrl._tcp"
    );
    let start = Instant::now();
    let end = start + Duration::from_secs_f64(opts.seconds.max(0.0));
    let mut next_announce = reannounce.map(|r| start + r);
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut int = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let invite_file = opts.invite_file.clone();
    loop {
        let wake = next_announce.map_or(end, |t| t.min(end));
        tokio::select! {
            _ = term.recv() => {
                tracing::info!("ctrl: stopping (SIGTERM)");
                break;
            }
            _ = int.recv() => {
                tracing::info!("ctrl: stopping (SIGINT)");
                break;
            }
            _ = tokio::time::sleep_until(wake) => {
                if Instant::now() >= end {
                    tracing::info!("ctrl: stopping (time is up)");
                    break;
                }
                if let (Some(at), Some(every)) = (next_announce, reannounce) {
                    if at - start > REANNOUNCE_WINDOW {
                        next_announce = None;
                    } else {
                        published.stop().await;
                        published = Published::start(&advert)?;
                        tracing::info!("ctrl: re-announced");
                        next_announce = Some(at + every);
                    }
                }
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, addr)) => {
                    let peer = peer_text(addr);
                    tracing::info!(peer, "ctrl: connection");
                    let invite_file = invite_file.clone();
                    tokio::spawn(async move { serve(stream, &peer, invite_file.as_deref()).await });
                }
                Err(e) => tracing::warn!("ctrl: accept: {e}"),
            },
        }
    }
    published.stop().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn the_default_advert() {
        let a = Advert::new("02:11:22:33:44:55", 8082, env(&[]));
        assert_eq!(a.name, "iPhone");
        assert_eq!(a.txt, ["srcvers=566.25.21", "id=02:11:22:33:44:55"]);
        assert_eq!(
            a.commands(),
            [
                vec!["-s", "iPhone", "_carplay-ctrl._tcp", "8082", "srcvers=566.25.21", "id=02:11:22:33:44:55"],
                vec!["-s", "iPhone", "_device-info._tcp", "8082", "model=D84AP"],
            ]
        );
    }

    #[test]
    fn the_iphone_advert_and_the_other_switches() {
        let a = Advert::new("02:11:22:33:44:55", 8082, env(&[("CARPLAY_CTRL_IPHONE", "1")]));
        assert_eq!(a.txt, ["id=02:11:22:33:44:55", "srcvers=1005.13.1"]);
        assert_eq!(a.model.as_deref(), Some("V53AP"));
        let a = Advert::new(
            "02:11:22:33:44:55",
            9000,
            env(&[
                ("CARPLAY_CTRL_NAME", "sender"),
                ("CARPLAY_CTRL_SRCVERS", "950.7.1"),
                ("CARPLAY_CTRL_DEVICE_INFO", "0"),
            ]),
        );
        assert_eq!(a.commands(), [vec!["-s", "sender", "_carplay-ctrl._tcp", "9000", "srcvers=950.7.1", "id=02:11:22:33:44:55"]]);
        let a = Advert::new("x", 1, env(&[("CARPLAY_CTRL_MODEL", "D74AP")]));
        assert_eq!(a.model.as_deref(), Some("D74AP"));
    }

    #[tokio::test]
    async fn every_request_gets_200_and_the_invite_is_written() {
        let dir = std::env::temp_dir().join(format!("carplay-ctrl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("invite");
        let (mut car, phone) = tokio::io::duplex(4096);
        let server = tokio::spawn({
            let file = file.clone();
            async move { serve(phone, "fe80::1%3", Some(&file)).await }
        });
        // A request with a body, split across writes, then the invite on the same connection.
        car.write_all(b"POST /x HTTP/1.1\r\nContent-Length: 5\r\n\r\nab").await.unwrap();
        car.write_all(b"cde").await.unwrap();
        car.write_all(b"GET /ctrl-int/1/connect HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
        let mut got = vec![0u8; 38];
        car.read_exact(&mut got).await.unwrap();
        assert_eq!(got, b"HTTP/1.1 200 OK\r\n\r\nHTTP/1.1 200 OK\r\n\r\n");
        drop(car);
        assert!(server.await.unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "fe80::1%3\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_connect_path_is_an_invite() {
        assert!(is_invite("GET /ctrl-int/1/connect HTTP/1.1"));
        assert!(!is_invite("GET /info HTTP/1.1"));
        assert!(!is_invite(""));
    }

    #[test]
    fn mapped_addresses_read_as_ipv4() {
        let a: SocketAddr = "[::ffff:192.168.1.20]:5000".parse().unwrap();
        assert_eq!(peer_text(a), "192.168.1.20");
    }
}
