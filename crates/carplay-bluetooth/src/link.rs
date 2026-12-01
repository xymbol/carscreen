//! The iAP2 link layer, without I/O: detect, SYN, sequence numbers,
//! acknowledgements and retransmission (libs/iap2 "Session flow" steps 2 to
//! 5, libs/bluetooth "The iAP2 exchange" step 2).
//!
//! Feed it received bytes with [`LinkCore::receive`], queue control session
//! payloads with [`LinkCore::send`], write out [`LinkCore::take_output`], and
//! call [`LinkCore::handle_timeout`] at [`LinkCore::poll_timeout`].

use std::collections::VecDeque;
use std::time::Duration;

use iap2::{DETECT, Flag, Flags, Frame, HEADER_LEN, Packet, Session, SynParams};
use tokio::time::Instant;

/// Sequence number of the phone's SYN+ACK. The reference starts at `0x9d`.
pub const INITIAL_SEQ: u8 = 0x9d;

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("iAP2 framing: {0}")]
    Framing(#[from] iap2::Error),
    #[error("the head unit's SYN has no control session")]
    NoControlSession,
    #[error("the head unit reset the link")]
    Reset,
    #[error("packet {seq:#04x} unacknowledged after {retries} retransmissions")]
    RetransmissionsExhausted { seq: u8, retries: u8 },
    #[error("payload of {len} bytes exceeds the head unit's packet limit of {max}")]
    TooLarge { len: usize, max: usize },
    #[error("cannot send before the link is synchronized")]
    NotSynced,
}

/// Something the link layer has to tell its user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkEvent {
    /// The head unit acknowledged the phone's SYN+ACK: the link is up.
    /// Raised again if the head unit starts the link over with a new SYN.
    Synced { control_session: u8 },
    /// A data packet arrived on the control session.
    Control(Vec<u8>),
}

#[derive(Debug)]
struct InFlight {
    seq: u8,
    session_id: u8,
    payload: Vec<u8>,
    syn: bool,
    sent_at: Instant,
    retries: u8,
}

#[derive(Debug, Default)]
pub struct LinkCore {
    rx_buf: Vec<u8>,
    output: Vec<u8>,
    events: VecDeque<LinkEvent>,
    params: Option<SynParams>,
    control_session: u8,
    synced: bool,
    /// Last sequence number the phone used.
    tx_seq: u8,
    /// Last in-order sequence number received from the head unit.
    rx_seq: u8,
    in_flight: VecDeque<InFlight>,
    queue: VecDeque<(u8, Vec<u8>)>,
    unacked_received: u8,
    ack_deadline: Option<Instant>,
    /// The head unit acknowledged a data packet since the last SYN.
    data_acked: bool,
}

/// Logs one link packet: direction, flags, numbers and, on the control
/// session, message and parameter ids only (never parameter data, which
/// can hold the Wi-Fi passphrase).
fn log_packet(direction: &str, packet: &Packet, control_session: Option<u8>) {
    let flags = packet.control.names().join("|");
    let seq = format_args!("{:#04x}", packet.seq);
    let ack = format_args!("{:#04x}", packet.ack);
    let is_control = !packet.payload.is_empty()
        && !packet.control.contains(Flag::Syn)
        && control_session == Some(packet.session_id);
    if !is_control {
        tracing::info!(
            direction,
            flags,
            seq = %seq,
            ack = %ack,
            session = packet.session_id,
            len = packet.payload.len(),
            "iAP2 packet"
        );
        return;
    }
    let messages = match iap2::decode_messages(&packet.payload) {
        Ok(messages) => messages
            .iter()
            .map(|m| {
                let params: Vec<String> = m.params.iter().map(|p| p.id.to_string()).collect();
                format!("{:04x}[{}]", m.id, params.join(","))
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(err) => format!("undecodable ({err})"),
    };
    tracing::info!(
        direction,
        flags,
        seq = %seq,
        ack = %ack,
        session = packet.session_id,
        len = packet.payload.len(),
        %messages,
        "iAP2 packet"
    );
}

impl LinkCore {
    pub fn new() -> Self {
        Self::default()
    }

    /// The head unit's SYN parameters, once received.
    pub fn params(&self) -> Option<&SynParams> {
        self.params.as_ref()
    }

    pub fn is_synced(&self) -> bool {
        self.synced
    }

    /// True once the head unit has acknowledged a data packet since its
    /// last SYN; false while the first control message is still unanswered.
    pub fn data_acknowledged(&self) -> bool {
        self.data_acked
    }

    fn known_control_session(&self) -> Option<u8> {
        self.params.as_ref().map(|_| self.control_session)
    }

    /// Bytes to write to the transport, in order.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    pub fn poll_event(&mut self) -> Option<LinkEvent> {
        self.events.pop_front()
    }

    /// True when nothing is waiting to be sent or acknowledged.
    pub fn is_idle(&self) -> bool {
        self.in_flight.is_empty() && self.queue.is_empty() && self.ack_deadline.is_none()
    }

    /// Handles bytes received from the transport.
    pub fn receive(&mut self, data: &[u8], now: Instant) -> Result<(), LinkError> {
        self.rx_buf.extend_from_slice(data);
        let split = iap2::split_stream(&self.rx_buf)?;
        self.rx_buf = split.rest;
        if split.skipped > 0 {
            tracing::debug!(
                skipped = split.skipped,
                "skipped bytes before a frame start"
            );
        }
        for frame in split.frames {
            match frame {
                Frame::Detect => self.output.extend_from_slice(&DETECT),
                Frame::Packet(packet) => self.on_packet(packet, now)?,
            }
        }
        self.pump(now)?;
        Ok(())
    }

    /// Queues a payload for the control session. It goes out as soon as the
    /// head unit's `max_outstanding` window allows.
    pub fn send(&mut self, payload: Vec<u8>, now: Instant) -> Result<(), LinkError> {
        let params = self.params.as_ref().ok_or(LinkError::NotSynced)?;
        let max = usize::from(params.max_packet_length).max(HEADER_LEN + 2);
        let len = HEADER_LEN + payload.len() + 1;
        if len > max || payload.len() > iap2::MAX_PAYLOAD_LEN {
            return Err(LinkError::TooLarge {
                len: payload.len(),
                max: max - HEADER_LEN - 1,
            });
        }
        self.queue.push_back((self.control_session, payload));
        self.pump(now)
    }

    /// Sends a pending acknowledgement now instead of waiting for its timer.
    /// Field experiment (Toyota): a bare acknowledgement to show the link is
    /// alive while nothing else is sent.
    pub fn keep_alive(&mut self) -> Result<(), LinkError> {
        if self.synced {
            self.send_bare_ack()?;
        }
        Ok(())
    }

    pub fn flush_ack(&mut self) -> Result<(), LinkError> {
        if self.ack_deadline.is_some() {
            self.send_bare_ack()?;
        }
        Ok(())
    }

    /// The next instant [`Self::handle_timeout`] needs to run, if any.
    pub fn poll_timeout(&self) -> Option<Instant> {
        let retransmit = self
            .in_flight
            .front()
            .map(|f| f.sent_at + self.retransmit_timeout());
        match (retransmit, self.ack_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Runs the acknowledgement and retransmission timers.
    pub fn handle_timeout(&mut self, now: Instant) -> Result<(), LinkError> {
        if self.ack_deadline.is_some_and(|d| d <= now) {
            self.send_bare_ack()?;
        }
        let timeout = self.retransmit_timeout();
        let max_retries = self.params.as_ref().map_or(0, |p| p.max_retransmissions);
        let mut resend = Vec::new();
        for (i, flight) in self.in_flight.iter_mut().enumerate() {
            if flight.sent_at + timeout > now {
                continue;
            }
            if flight.retries >= max_retries {
                return Err(LinkError::RetransmissionsExhausted {
                    seq: flight.seq,
                    retries: flight.retries,
                });
            }
            flight.retries += 1;
            flight.sent_at = now;
            resend.push(i);
        }
        for i in resend {
            let flight = &self.in_flight[i];
            tracing::debug!(seq = flight.seq, retry = flight.retries, "retransmitting");
            let packet = Packet {
                control: if flight.syn {
                    Flags::empty().with(Flag::Syn).with(Flag::Ack)
                } else {
                    Flags::empty().with(Flag::Ack)
                },
                seq: flight.seq,
                ack: self.rx_seq,
                session_id: flight.session_id,
                payload: flight.payload.clone(),
            };
            self.write_packet(&packet)?;
            self.clear_ack();
        }
        Ok(())
    }

    fn retransmit_timeout(&self) -> Duration {
        let ms = self
            .params
            .as_ref()
            .map_or(1000, |p| p.retransmit_timeout_ms);
        Duration::from_millis(u64::from(ms.max(1)))
    }

    fn ack_delay(&self) -> Duration {
        // Hold an acknowledgement for half the head unit's cumulative
        // timeout, so a reply can carry it, and still answer well in time.
        let ms = self
            .params
            .as_ref()
            .map_or(0, |p| p.cumulative_ack_timeout_ms);
        Duration::from_millis(u64::from(ms / 2))
    }

    fn max_outstanding(&self) -> usize {
        self.params
            .as_ref()
            .map_or(1, |p| usize::from(p.max_outstanding.max(1)))
    }

    fn on_packet(&mut self, packet: Packet, now: Instant) -> Result<(), LinkError> {
        log_packet("rx", &packet, self.known_control_session());
        if packet.control.contains(Flag::Rst) {
            return Err(LinkError::Reset);
        }
        if packet.control.contains(Flag::Syn) {
            if !packet.control.contains(Flag::Ack) {
                self.on_syn(packet, now)?;
            }
            return Ok(());
        }
        if self.params.is_none() {
            tracing::debug!("ignoring a packet before the SYN");
            return Ok(());
        }
        if packet.control.contains(Flag::Ack) {
            self.on_ack(packet.ack);
        }
        if packet.payload.is_empty() || packet.control.contains(Flag::Eak) {
            return Ok(());
        }
        if packet.seq == self.rx_seq.wrapping_add(1) {
            self.rx_seq = packet.seq;
            self.schedule_ack(now)?;
            if packet.session_id == self.control_session {
                self.events.push_back(LinkEvent::Control(packet.payload));
            } else {
                tracing::debug!(
                    session = packet.session_id,
                    "ignoring a non-control session"
                );
            }
        } else {
            // A retransmission of something already received, or a gap:
            // repeat the last acknowledgement right away.
            tracing::debug!(
                seq = packet.seq,
                expected = self.rx_seq.wrapping_add(1),
                "out of order"
            );
            self.ack_deadline = Some(now);
        }
        Ok(())
    }

    fn on_syn(&mut self, packet: Packet, now: Instant) -> Result<(), LinkError> {
        let params = iap2::decode_syn(&packet.payload)?;
        let control = params
            .sessions
            .iter()
            .find(|s| s.kind == Session::CONTROL)
            .ok_or(LinkError::NoControlSession)?
            .id;
        tracing::debug!(?params, "SYN");
        // A new SYN starts the link over, whether it is a retransmission of
        // the first one or a restart.
        self.in_flight.clear();
        self.queue.clear();
        self.ack_deadline = None;
        self.unacked_received = 0;
        self.synced = false;
        self.data_acked = false;
        self.control_session = control;
        self.rx_seq = packet.seq;
        self.tx_seq = INITIAL_SEQ;
        let echo = Packet {
            control: Flags::empty().with(Flag::Syn).with(Flag::Ack),
            seq: INITIAL_SEQ,
            ack: packet.seq,
            session_id: 0,
            payload: packet.payload.clone(),
        };
        self.params = Some(params);
        self.write_packet(&echo)?;
        self.in_flight.push_back(InFlight {
            seq: INITIAL_SEQ,
            session_id: 0,
            payload: packet.payload,
            syn: true,
            sent_at: now,
            retries: 0,
        });
        Ok(())
    }

    fn on_ack(&mut self, ack: u8) {
        let Some(front) = self.in_flight.front() else {
            return;
        };
        let distance = usize::from(ack.wrapping_sub(front.seq));
        if distance >= self.in_flight.len() {
            return;
        }
        for flight in self.in_flight.drain(..=distance) {
            if !flight.syn {
                self.data_acked = true;
            }
            if flight.syn && !self.synced {
                self.synced = true;
                self.events.push_back(LinkEvent::Synced {
                    control_session: self.control_session,
                });
            }
        }
    }

    fn schedule_ack(&mut self, now: Instant) -> Result<(), LinkError> {
        self.unacked_received = self.unacked_received.saturating_add(1);
        let limit = self.params.as_ref().map_or(0, |p| p.max_cumulative_acks);
        if limit > 0 && self.unacked_received >= limit {
            return self.send_bare_ack();
        }
        if self.ack_deadline.is_none() {
            self.ack_deadline = Some(now + self.ack_delay());
        }
        Ok(())
    }

    fn clear_ack(&mut self) {
        self.ack_deadline = None;
        self.unacked_received = 0;
    }

    fn send_bare_ack(&mut self) -> Result<(), LinkError> {
        let packet = Packet {
            control: Flags::empty().with(Flag::Ack),
            seq: self.tx_seq,
            ack: self.rx_seq,
            session_id: 0,
            payload: Vec::new(),
        };
        self.write_packet(&packet)?;
        self.clear_ack();
        Ok(())
    }

    /// Sends queued payloads while the window allows.
    fn pump(&mut self, now: Instant) -> Result<(), LinkError> {
        while self.synced && self.in_flight.len() < self.max_outstanding() {
            let Some((session_id, payload)) = self.queue.pop_front() else {
                break;
            };
            self.tx_seq = self.tx_seq.wrapping_add(1);
            let packet = Packet {
                control: Flags::empty().with(Flag::Ack),
                seq: self.tx_seq,
                ack: self.rx_seq,
                session_id,
                payload,
            };
            self.write_packet(&packet)?;
            self.clear_ack();
            self.in_flight.push_back(InFlight {
                seq: packet.seq,
                session_id,
                payload: packet.payload,
                syn: false,
                sent_at: now,
                retries: 0,
            });
        }
        Ok(())
    }

    fn write_packet(&mut self, packet: &Packet) -> Result<(), LinkError> {
        log_packet("tx", packet, self.known_control_session());
        self.output.extend(iap2::encode_packet(packet)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYN: &str = "0101100003e801f40f00020002";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn packets(bytes: &[u8]) -> Vec<Packet> {
        let split = iap2::split_stream(bytes).unwrap();
        assert!(split.rest.is_empty());
        split
            .frames
            .into_iter()
            .map(|f| match f {
                Frame::Packet(p) => p,
                Frame::Detect => panic!("unexpected detect"),
            })
            .collect()
    }

    fn hu(flags: &[Flag], seq: u8, ack: u8, session_id: u8, payload: Vec<u8>) -> Vec<u8> {
        iap2::encode_packet(&Packet {
            control: flags.iter().copied().collect(),
            seq,
            ack,
            session_id,
            payload,
        })
        .unwrap()
    }

    /// A link that has answered the SYN and been acknowledged.
    fn synced_link(syn: &str, now: Instant) -> LinkCore {
        let mut link = LinkCore::new();
        link.receive(&hu(&[Flag::Syn], 0x40, 0, 0, hex(syn)), now)
            .unwrap();
        let out = packets(&link.take_output());
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].control,
            Flags::empty().with(Flag::Syn).with(Flag::Ack)
        );
        assert_eq!((out[0].seq, out[0].ack), (INITIAL_SEQ, 0x40));
        assert_eq!(out[0].payload, hex(syn));
        link.receive(&hu(&[Flag::Ack], 0x40, INITIAL_SEQ, 0, vec![]), now)
            .unwrap();
        assert_eq!(
            link.poll_event(),
            Some(LinkEvent::Synced { control_session: 2 })
        );
        link
    }

    #[test]
    fn answers_detect_with_detect() {
        let mut link = LinkCore::new();
        let now = Instant::now();
        link.receive(&DETECT[..3], now).unwrap();
        assert!(link.take_output().is_empty());
        link.receive(&DETECT[3..], now).unwrap();
        assert_eq!(link.take_output(), DETECT);
    }

    #[test]
    fn waits_for_each_ack_with_max_outstanding_one() {
        let now = Instant::now();
        let mut link = synced_link(SYN, now);
        link.send(vec![1], now).unwrap();
        link.send(vec![2], now).unwrap();
        let out = packets(&link.take_output());
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].seq, out[0].session_id), (INITIAL_SEQ + 1, 2));
        link.receive(&hu(&[Flag::Ack], 0x40, INITIAL_SEQ + 1, 0, vec![]), now)
            .unwrap();
        let out = packets(&link.take_output());
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].seq, out[0].payload.clone()),
            (INITIAL_SEQ + 2, vec![2])
        );
    }

    #[test]
    fn sends_several_with_a_wider_window() {
        let now = Instant::now();
        // max_outstanding 3, max_cumulative_acks 2, control session 1.
        let mut link = LinkCore::new();
        link.receive(
            &hu(&[Flag::Syn], 7, 0, 0, hex("0103ffff07d003e81e02010001")),
            now,
        )
        .unwrap();
        link.take_output();
        link.receive(&hu(&[Flag::Ack], 7, INITIAL_SEQ, 0, vec![]), now)
            .unwrap();
        assert_eq!(
            link.poll_event(),
            Some(LinkEvent::Synced { control_session: 1 })
        );
        for i in 0..4 {
            link.send(vec![i], now).unwrap();
        }
        assert_eq!(packets(&link.take_output()).len(), 3);
        // One cumulative ack for the first two frees two slots, one left to send.
        link.receive(&hu(&[Flag::Ack], 7, INITIAL_SEQ + 2, 0, vec![]), now)
            .unwrap();
        let out = packets(&link.take_output());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].seq, INITIAL_SEQ + 4);
        // The second data packet received triggers an immediate ack.
        link.receive(&hu(&[Flag::Ack], 8, INITIAL_SEQ + 2, 1, vec![9]), now)
            .unwrap();
        assert!(link.take_output().is_empty());
        link.receive(&hu(&[Flag::Ack], 9, INITIAL_SEQ + 2, 1, vec![9]), now)
            .unwrap();
        let out = packets(&link.take_output());
        assert_eq!(out.len(), 1);
        assert!(out[0].payload.is_empty());
        assert_eq!((out[0].seq, out[0].ack), (INITIAL_SEQ + 4, 9));
    }

    #[test]
    fn piggybacks_or_sends_a_bare_ack_in_time() {
        let now = Instant::now();
        let mut link = synced_link(SYN, now);
        link.receive(&hu(&[Flag::Ack], 0x41, INITIAL_SEQ, 2, vec![1]), now)
            .unwrap();
        assert_eq!(link.poll_event(), Some(LinkEvent::Control(vec![1])));
        assert!(link.take_output().is_empty());
        let deadline = link.poll_timeout().unwrap();
        assert!(deadline <= now + Duration::from_millis(500));
        link.handle_timeout(deadline).unwrap();
        let out = packets(&link.take_output());
        assert_eq!(
            (out[0].seq, out[0].ack, out[0].payload.len()),
            (INITIAL_SEQ, 0x41, 0)
        );

        link.receive(&hu(&[Flag::Ack], 0x42, INITIAL_SEQ, 2, vec![2]), now)
            .unwrap();
        link.send(vec![3], now).unwrap();
        let out = packets(&link.take_output());
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].seq, out[0].ack), (INITIAL_SEQ + 1, 0x42));
        assert!(link.ack_deadline.is_none());
    }

    #[test]
    fn retransmits_then_gives_up() {
        let now = Instant::now();
        // retransmit 1000 ms, max 2 retransmissions.
        let mut link = synced_link("0101100003e801f40200020002", now);
        link.send(vec![5], now).unwrap();
        link.take_output();
        for second in 1..=2 {
            let t = link.poll_timeout().unwrap();
            assert_eq!(t - now, Duration::from_secs(second));
            link.handle_timeout(t).unwrap();
            let out = packets(&link.take_output());
            assert_eq!(
                (out[0].seq, out[0].payload.clone()),
                (INITIAL_SEQ + 1, vec![5])
            );
        }
        let t = link.poll_timeout().unwrap();
        assert_eq!(t - now, Duration::from_secs(3));
        assert!(matches!(
            link.handle_timeout(t),
            Err(LinkError::RetransmissionsExhausted { retries: 2, .. })
        ));
    }

    #[test]
    fn duplicates_are_acked_not_delivered() {
        let now = Instant::now();
        let mut link = synced_link(SYN, now);
        let data = hu(&[Flag::Ack], 0x41, INITIAL_SEQ, 2, vec![1]);
        link.receive(&data, now).unwrap();
        assert!(link.poll_event().is_some());
        link.flush_ack().unwrap();
        link.take_output();
        link.receive(&data, now).unwrap();
        assert_eq!(link.poll_event(), None);
        link.handle_timeout(now).unwrap();
        let out = packets(&link.take_output());
        assert_eq!((out[0].ack, out[0].payload.len()), (0x41, 0));
    }

    #[test]
    fn retransmits_an_unacknowledged_syn_ack() {
        let now = Instant::now();
        let mut link = LinkCore::new();
        link.receive(&hu(&[Flag::Syn], 1, 0, 0, hex(SYN)), now)
            .unwrap();
        link.take_output();
        assert!(link.send(vec![1], now).is_ok());
        assert!(
            link.take_output().is_empty(),
            "no data before the link is up"
        );
        let t = link.poll_timeout().unwrap();
        link.handle_timeout(t).unwrap();
        let out = packets(&link.take_output());
        assert!(out[0].control.contains(Flag::Syn));
    }
    #[test]
    fn tracks_whether_any_data_was_acknowledged() {
        let now = Instant::now();
        let mut link = synced_link(SYN, now);
        assert!(!link.data_acknowledged());
        link.send(vec![1], now).unwrap();
        link.take_output();
        assert!(!link.data_acknowledged());
        link.receive(&hu(&[Flag::Ack], 0x40, INITIAL_SEQ + 1, 0, vec![]), now)
            .unwrap();
        assert!(link.data_acknowledged());
        // A new SYN starts over.
        link.receive(&hu(&[Flag::Syn], 0x50, 0, 0, hex(SYN)), now)
            .unwrap();
        assert!(!link.data_acknowledged());
    }
}
