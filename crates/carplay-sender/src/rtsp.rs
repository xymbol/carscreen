//! RTSP/1.0 messages, and a TCP connection that carries them in the clear or
//! in encrypted channel frames.

use anyhow::{Context, Result, anyhow, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::trace;

pub const USER_AGENT: &str = "AirPlay/566.25.21";
pub const PLIST: &str = "application/x-apple-binary-plist";
pub const TLV8: &str = "application/pairing+tlv8";
const MAX_HEADER: usize = 64 * 1024;
const MAX_BODY: usize = 16 * 1024 * 1024;

/// A request or a response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The request line or status line.
    pub start: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Message {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn cseq(&self) -> Option<&str> {
        self.header("CSeq")
    }

    /// The status code, if this is a response.
    pub fn status(&self) -> Option<u16> {
        let rest = self.start.strip_prefix("RTSP/1.0 ")?;
        rest.split(' ').next()?.parse().ok()
    }

    /// Method and path, if this is a request.
    pub fn request_line(&self) -> Option<(&str, &str)> {
        let mut parts = self.start.split(' ');
        let method = parts.next()?;
        let path = parts.next()?;
        (parts.next()? == "RTSP/1.0").then_some((method, path))
    }
}

/// Takes one complete message off the front of `buf`, if there is one.
pub fn parse(buf: &mut Vec<u8>) -> Result<Option<Message>> {
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        if buf.len() > MAX_HEADER {
            bail!("RTSP header longer than {MAX_HEADER} bytes");
        }
        return Ok(None);
    };
    let head = std::str::from_utf8(&buf[..end]).context("RTSP header is not UTF-8")?;
    let mut lines = head.split("\r\n");
    let start = lines.next().unwrap_or_default().to_owned();
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| anyhow!("bad RTSP header line {line:?}"))?;
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    let length = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Content-Length"))
        .map(|(_, v)| v.parse::<usize>())
        .transpose()
        .context("bad Content-Length")?
        .unwrap_or(0);
    if length > MAX_BODY {
        bail!("RTSP body of {length} bytes is too large");
    }
    let total = end + 4 + length;
    if buf.len() < total {
        return Ok(None);
    }
    let body = buf[end + 4..total].to_vec();
    buf.drain(..total);
    Ok(Some(Message {
        start,
        headers,
        body,
    }))
}

fn encode(start: &str, headers: &[(&str, String)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("{start}\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut out = out.into_bytes();
    out.extend_from_slice(body);
    out
}

/// The `X-Apple-Device-ID` value for a colon-separated device ID such as
/// `02:11:22:33:44:55`: `0x` and 12 lower-case hex digits.
pub fn device_id_header(device_id: &str) -> Result<String> {
    let hex: String = device_id
        .chars()
        .filter(|&c| c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("device ID {device_id:?} is not 6 hex bytes");
    }
    Ok(format!("0x{hex}"))
}

/// The identity headers every control request carries with the
/// `CARPLAY_DEVICE_HEADERS=1` field switch on; none with it off.
pub fn device_headers(
    enabled: bool,
    device_id: &str,
    name: &str,
) -> Result<Vec<(&'static str, String)>> {
    if !enabled {
        return Ok(Vec::new());
    }
    Ok(vec![
        ("X-Apple-Device-ID", device_id_header(device_id)?),
        ("X-Apple-Client-Name", name.to_owned()),
    ])
}

/// A request's bytes: CSeq, User-Agent, the connection's own headers, the
/// call's headers, then Content-Type.
fn encode_request(
    method: &str,
    path: &str,
    cseq: u64,
    own: &[(&'static str, String)],
    headers: &[(&str, String)],
    content_type: Option<&str>,
    body: &[u8],
) -> Vec<u8> {
    let mut all: Vec<(&str, String)> = vec![
        ("CSeq", cseq.to_string()),
        ("User-Agent", USER_AGENT.to_owned()),
    ];
    all.extend(own.iter().cloned());
    all.extend(headers.iter().cloned());
    if let Some(content_type) = content_type {
        all.push(("Content-Type", content_type.to_owned()));
    }
    encode(&format!("{method} {path} RTSP/1.0"), &all, body)
}

/// One direction's key and counter.
struct Sealer {
    key: [u8; 32],
    counter: u64,
}

/// A TCP connection carrying RTSP, optionally inside encrypted frames.
pub struct Connection {
    name: &'static str,
    stream: TcpStream,
    read: Option<Sealer>,
    write: Option<Sealer>,
    /// Received bytes not yet decrypted (only while encrypted).
    raw: Vec<u8>,
    /// Plaintext not yet parsed into a message.
    plain: Vec<u8>,
    cseq: u64,
    /// Headers added to every request this connection sends.
    headers: Vec<(&'static str, String)>,
}

impl Connection {
    pub fn new(name: &'static str, stream: TcpStream) -> Self {
        Self {
            name,
            stream,
            read: None,
            write: None,
            raw: Vec::new(),
            plain: Vec::new(),
            cseq: 0,
            headers: Vec::new(),
        }
    }

    /// Adds these headers to every request from now on.
    pub fn set_headers(&mut self, headers: Vec<(&'static str, String)>) {
        self.headers = headers;
    }

    pub fn stream(&self) -> &TcpStream {
        &self.stream
    }

    /// From now on every byte in both directions is framed and encrypted.
    pub fn encrypt(&mut self, keys: airplay::ChannelKeys) {
        self.read = Some(Sealer {
            key: keys.read_key,
            counter: 0,
        });
        self.write = Some(Sealer {
            key: keys.write_key,
            counter: 0,
        });
        self.raw.append(&mut self.plain);
    }

    async fn send_bytes(&mut self, data: &[u8]) -> Result<()> {
        match &mut self.write {
            Some(sealer) => {
                let sealed = airplay::seal_frames(
                    &sealer.key,
                    sealer.counter,
                    data,
                    airplay::DEFAULT_MAX_CHUNK,
                )?;
                sealer.counter = sealed.counter;
                self.stream.write_all(&sealed.data).await?;
            }
            None => self.stream.write_all(data).await?,
        }
        Ok(())
    }

    /// Reads the next message from the peer.
    pub async fn read_message(&mut self) -> Result<Message> {
        let mut chunk = vec![0u8; 16 * 1024];
        loop {
            if let Some(message) = parse(&mut self.plain)? {
                trace!(channel = self.name, start = %message.start, "rtsp: received");
                return Ok(message);
            }
            let n = self.stream.read(&mut chunk).await?;
            if n == 0 {
                bail!("{} channel closed by the receiver", self.name);
            }
            match &mut self.read {
                Some(sealer) => {
                    self.raw.extend_from_slice(&chunk[..n]);
                    let opened = airplay::open_frames(&sealer.key, sealer.counter, &self.raw)
                        .with_context(|| format!("{} channel decryption", self.name))?;
                    sealer.counter = opened.counter;
                    self.plain.extend_from_slice(&opened.plaintext);
                    let consumed = self.raw.len() - opened.rest.len();
                    self.raw.drain(..consumed);
                }
                None => self.plain.extend_from_slice(&chunk[..n]),
            }
        }
    }

    /// Sends a request and waits for its response. A non-2xx status is an
    /// error.
    pub async fn request(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<Message> {
        let cseq = self.cseq;
        self.cseq += 1;
        let data = encode_request(
            method,
            path,
            cseq,
            &self.headers,
            headers,
            content_type,
            body,
        );
        trace!(channel = self.name, method, path, cseq, "rtsp: sending");
        self.send_bytes(&data).await?;
        let response = self.read_message().await?;
        let status = response
            .status()
            .ok_or_else(|| anyhow!("expected a response, got {:?}", response.start))?;
        if response.cseq() != Some(cseq.to_string().as_str()) {
            bail!(
                "{method} {path}: response CSeq {:?}, expected {cseq}",
                response.cseq()
            );
        }
        if !(200..300).contains(&status) {
            bail!("{method} {path} failed: {}", response.start);
        }
        Ok(response)
    }

    /// Answers a request received from the peer.
    pub async fn respond(
        &mut self,
        request: &Message,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<()> {
        let mut headers: Vec<(&str, String)> = Vec::new();
        if let Some(cseq) = request.cseq() {
            headers.push(("CSeq", cseq.to_owned()));
        }
        if let Some(content_type) = content_type {
            headers.push(("Content-Type", content_type.to_owned()));
        }
        let data = encode("RTSP/1.0 200 OK", &headers, body);
        self.send_bytes(&data).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_response_with_a_body_in_pieces() {
        let mut buf = b"RTSP/1.0 200 OK\r\nCSeq: 3\r\ncontent-length: 4\r\n\r\nab".to_vec();
        assert_eq!(parse(&mut buf).unwrap(), None);
        buf.extend_from_slice(b"cdRTSP");
        let message = parse(&mut buf).unwrap().unwrap();
        assert_eq!(message.status(), Some(200));
        assert_eq!(message.cseq(), Some("3"));
        assert_eq!(message.body, b"abcd");
        assert_eq!(buf, b"RTSP");
    }

    #[test]
    fn parses_a_request_line() {
        let mut buf = b"POST /command RTSP/1.0\r\nCSeq: 0\r\n\r\n".to_vec();
        let message = parse(&mut buf).unwrap().unwrap();
        assert_eq!(message.request_line(), Some(("POST", "/command")));
        assert_eq!(message.status(), None);
    }

    #[test]
    fn formats_the_device_id_header() {
        assert_eq!(
            device_id_header("02:11:22:33:44:55").unwrap(),
            "0x021122334455"
        );
        assert_eq!(
            device_id_header("02:11:22:33:44:55").unwrap(),
            "0x021122334455"
        );
        assert!(device_id_header("02:11:22:33:44").is_err());
        assert!(device_id_header("02:11:22:33:44:5G").is_err());
    }

    fn parsed_request(enabled: bool) -> Message {
        let own = device_headers(enabled, "02:11:22:33:44:55", "iPhone").unwrap();
        let mut buf = encode_request("POST", "/pair-setup", 0, &own, &[], Some(TLV8), b"x");
        parse(&mut buf).unwrap().unwrap()
    }

    #[test]
    fn requests_carry_device_headers_when_enabled() {
        let message = parsed_request(true);
        assert_eq!(message.header("X-Apple-Device-ID"), Some("0x021122334455"));
        assert_eq!(message.header("X-Apple-Client-Name"), Some("iPhone"));
        assert_eq!(message.header("User-Agent"), Some(USER_AGENT));
        assert_eq!(message.body, b"x");
    }

    #[test]
    fn requests_carry_no_device_headers_when_disabled() {
        let message = parsed_request(false);
        assert_eq!(message.header("X-Apple-Device-ID"), None);
        assert_eq!(message.header("X-Apple-Client-Name"), None);
    }
}
