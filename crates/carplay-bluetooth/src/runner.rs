//! Drives the link and the exchange over any byte stream.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::exchange::{Exchange, ExchangeError, ExchangeEvent, ExchangeOptions, PhoneIdentity};
use crate::link::{LinkCore, LinkError, LinkEvent};
use crate::order::Order;

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("transport: {0}")]
    Io(#[from] std::io::Error),
    #[error("link: {0}")]
    Link(#[from] LinkError),
    /// The link gave up on the first control message: the head unit never
    /// acknowledged it. The next attempt should use the other order.
    #[error("the car never acknowledged the first control message ({order} order)")]
    FirstMessageUnacknowledged { order: Order },
    #[error("exchange stopped: {0}")]
    Exchange(#[from] ExchangeError),
}

/// Runs the phone's side of iAP2 over `stream` in `order` until the head
/// unit closes it, sending progress (including the Wi-Fi details) to
/// `events`.
///
/// Returns `Ok` when the stream ends, and an error when the link fails or
/// the exchange has to stop (for example an empty signature);
/// [`RunError::FirstMessageUnacknowledged`] when the link gave up because the
/// head unit never acknowledged the first control message. After the
/// Wi-Fi details it keeps acknowledging the head unit, as the link must stay
/// up during the AirPlay session.
pub async fn run_link<S>(
    stream: S,
    identity: PhoneIdentity,
    order: Order,
    events: mpsc::UnboundedSender<ExchangeEvent>,
) -> Result<(), RunError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    run_exchange(stream, identity, ExchangeOptions::bluetooth(order), events).await
}

/// [`run_link`] with every exchange option given: the same link and
/// exchange over RFCOMM or over the AirPlay session's iAP2 tunnel.
pub async fn run_exchange<S>(
    mut stream: S,
    identity: PhoneIdentity,
    options: ExchangeOptions,
    events: mpsc::UnboundedSender<ExchangeEvent>,
) -> Result<(), RunError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let order = options.order;
    let mut link = LinkCore::new();
    let mut exchange: Option<Exchange> = None;
    let mut buf = vec![0u8; 4096];
    // Field experiment (Toyota drops CarPlay 60 s after the Wi-Fi details on a
    // silent link): CARPLAY_LINK_KEEPALIVE=<seconds> sends a bare
    // acknowledgement that often once the link is synced.
    let keepalive = std::env::var("CARPLAY_LINK_KEEPALIVE")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&s| s > 0)
        .map(std::time::Duration::from_secs);
    let mut keepalive_timer =
        tokio::time::interval(keepalive.unwrap_or(std::time::Duration::from_secs(3600)));
    keepalive_timer.tick().await;

    let result = loop {
        let out = link.take_output();
        if !out.is_empty() {
            stream.write_all(&out).await?;
            stream.flush().await?;
        }
        let deadline = link.poll_timeout();
        let repeat = exchange.as_ref().and_then(Exchange::next_repeat);
        let step: Result<bool, RunError> = tokio::select! {
            read = stream.read(&mut buf) => match read {
                Ok(0) => Ok(false),
                Ok(n) => link.receive(&buf[..n], Instant::now()).map(|()| true).map_err(Into::into),
                Err(err) => Err(err.into()),
            },
            () = sleep_until(deadline), if deadline.is_some() => {
                link.handle_timeout(Instant::now()).map(|()| true).map_err(Into::into)
            }
            _ = keepalive_timer.tick(), if keepalive.is_some() => {
                link.keep_alive().map(|()| true).map_err(Into::into)
            }
            () = sleep_until(repeat), if repeat.is_some() => {
                send_repeats(&mut link, exchange.as_mut()).map(|()| true)
            }
        };
        match step {
            Ok(true) => {}
            Ok(false) => break Ok(()),
            Err(RunError::Link(LinkError::RetransmissionsExhausted { .. }))
                if link.is_synced() && !link.data_acknowledged() =>
            {
                break Err(RunError::FirstMessageUnacknowledged { order });
            }
            Err(err) => break Err(err),
        }
        if let Err(err) = process_events(&mut link, &mut exchange, &identity, options, &events) {
            break Err(err);
        }
    };

    if matches!(result, Err(RunError::Exchange(_))) {
        // Acknowledge what we received before going quiet.
        link.flush_ack()?;
        let out = link.take_output();
        if !out.is_empty() {
            stream.write_all(&out).await?;
            stream.flush().await?;
        }
    }
    result
}

async fn sleep_until(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    }
}

fn send_repeats(link: &mut LinkCore, exchange: Option<&mut Exchange>) -> Result<(), RunError> {
    let now = Instant::now();
    for message in exchange.map(|ex| ex.tick(now)).unwrap_or_default() {
        link.send(encode(&message), now)?;
    }
    Ok(())
}

fn process_events(
    link: &mut LinkCore,
    exchange: &mut Option<Exchange>,
    identity: &PhoneIdentity,
    options: ExchangeOptions,
    events: &mpsc::UnboundedSender<ExchangeEvent>,
) -> Result<(), RunError> {
    let order = options.order;
    while let Some(event) = link.poll_event() {
        let now = Instant::now();
        match event {
            LinkEvent::Synced { control_session } => {
                tracing::info!(control_session, %order, tunnel = options.tunnel, "iAP2 link up");
                let ex = exchange.insert(Exchange::with_options(identity.clone(), options));
                for message in ex.start() {
                    link.send(encode(&message), now)?;
                }
            }
            LinkEvent::Control(payload) => {
                let Some(ex) = exchange.as_mut() else {
                    continue;
                };
                let messages = match iap2::decode_messages(&payload) {
                    Ok(messages) => messages,
                    Err(err) => {
                        tracing::warn!(%err, "undecodable control payload, ignored");
                        continue;
                    }
                };
                for message in &messages {
                    let reaction = ex.handle(message)?;
                    for out in &reaction.send {
                        link.send(encode(out), now)?;
                    }
                    if let Some(event) = reaction.event {
                        let _ = events.send(event);
                    }
                }
            }
        }
    }
    Ok(())
}

fn encode(message: &iap2::Message) -> Vec<u8> {
    iap2::encode_message(message).expect("phone messages are small")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exchange::Answers;
    use iap2::{DETECT, Flag, Flags, Frame, Message, Packet, Param};
    use std::time::Duration;
    use tokio::io::DuplexStream;

    /// The Peugeot's SYN: retransmit 2000 ms, 30 retransmissions, control
    /// session 10.
    const PEUGEOT_SYN: [u8; 13] = [
        0x01, 0x05, 0x10, 0x00, 0x07, 0xd0, 0x01, 0xf4, 0x1e, 0x05, 0x0a, 0x00, 0x01,
    ];

    /// Plays a head unit that completes the SYN and then ignores every data
    /// packet, as the Peugeot did; returns the phone's result and the id of
    /// the first message it sent.
    async fn ignoring_head_unit(order: Order) -> (Result<(), RunError>, u16) {
        let (phone_io, mut hu) = tokio::io::duplex(1 << 16);
        let identity = PhoneIdentity::new("Test", "02:11:22:33:44:55").unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let phone = tokio::spawn(run_link(phone_io, identity, order, tx));
        hu.write_all(&DETECT).await.unwrap();
        let syn = Packet {
            control: Flags::empty().with(Flag::Syn),
            seq: 0,
            ack: 0,
            session_id: 0,
            payload: PEUGEOT_SYN.to_vec(),
        };
        hu.write_all(&iap2::encode_packet(&syn).unwrap())
            .await
            .unwrap();
        let mut rx = Vec::new();
        let mut buf = [0u8; 1024];
        let mut first = None;
        let mut acked = false;
        while first.is_none() {
            let n = hu.read(&mut buf).await.unwrap();
            rx.extend_from_slice(&buf[..n]);
            let split = iap2::split_stream(&rx).unwrap();
            rx = split.rest;
            for frame in split.frames {
                let Frame::Packet(p) = frame else { continue };
                if p.control.contains(Flag::Syn) && !acked {
                    let ack = Packet {
                        control: Flags::empty().with(Flag::Ack),
                        seq: 0,
                        ack: p.seq,
                        session_id: 0,
                        payload: vec![],
                    };
                    hu.write_all(&iap2::encode_packet(&ack).unwrap())
                        .await
                        .unwrap();
                    acked = true;
                } else if !p.payload.is_empty() && first.is_none() {
                    first = Some(iap2::decode_messages(&p.payload).unwrap()[0].id);
                }
            }
        }
        // Keep reading (and ignoring) until the phone gives up.
        let reader = tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            while hu.read(&mut buf).await.is_ok_and(|n| n > 0) {}
        });
        let result = phone.await.unwrap();
        reader.abort();
        (result, first.unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn reports_an_unacknowledged_first_message_with_its_order() {
        for (order, first_id) in [
            (Order::AuthFirst, 0xaa00),
            (Order::IdentificationFirst, 0x1d00),
        ] {
            let (result, first) = ignoring_head_unit(order).await;
            assert_eq!(first, first_id);
            assert!(
                matches!(result, Err(RunError::FirstMessageUnacknowledged { order: o }) if o == order),
                "{result:?}"
            );
        }
    }

    /// A head unit that acknowledges every data packet from the phone.
    struct HeadUnit {
        io: DuplexStream,
        rx: Vec<u8>,
        seq: u8,
        phone_seq: u8,
        received: std::collections::VecDeque<Message>,
    }

    impl HeadUnit {
        async fn connect(io: DuplexStream) -> Self {
            let mut hu = Self {
                io,
                rx: Vec::new(),
                seq: 0,
                phone_seq: 0,
                received: Default::default(),
            };
            hu.io.write_all(&DETECT).await.unwrap();
            hu.write(Flags::empty().with(Flag::Syn), 0, PEUGEOT_SYN.to_vec())
                .await;
            hu
        }

        async fn write(&mut self, control: Flags, session_id: u8, payload: Vec<u8>) {
            let packet = Packet {
                control,
                seq: self.seq,
                ack: self.phone_seq,
                session_id,
                payload,
            };
            self.io
                .write_all(&iap2::encode_packet(&packet).unwrap())
                .await
                .unwrap();
        }

        async fn send(&mut self, id: u16, params: Vec<Param>) {
            self.seq = self.seq.wrapping_add(1);
            let payload = iap2::encode_message(&Message { id, params }).unwrap();
            self.write(Flags::empty().with(Flag::Ack), 10, payload)
                .await;
        }

        /// The next control message from the phone, acknowledged.
        async fn next(&mut self) -> Message {
            let mut buf = [0u8; 1024];
            loop {
                if let Some(message) = self.received.pop_front() {
                    return message;
                }
                let n = self.io.read(&mut buf).await.unwrap();
                assert!(n > 0, "phone closed the stream");
                self.rx.extend_from_slice(&buf[..n]);
                let split = iap2::split_stream(&self.rx).unwrap();
                self.rx = split.rest;
                for frame in split.frames {
                    let Frame::Packet(p) = frame else { continue };
                    if p.control.contains(Flag::Syn) || !p.payload.is_empty() {
                        self.phone_seq = p.seq;
                        self.write(Flags::empty().with(Flag::Ack), 0, vec![]).await;
                    }
                    if !p.control.contains(Flag::Syn) && !p.payload.is_empty() {
                        self.received
                            .extend(iap2::decode_messages(&p.payload).unwrap());
                    }
                }
            }
        }

        async fn expect(&mut self, id: u16) -> Message {
            let message = self.next().await;
            assert_eq!(message.id, id, "{message:?}");
            message
        }
    }

    /// A phone in tunnel mode playing, and a head unit past identification.
    async fn playing_tunnel() -> (HeadUnit, tokio::task::JoinHandle<Result<(), RunError>>) {
        let (phone_io, hu_io) = tokio::io::duplex(1 << 16);
        let identity = PhoneIdentity::new("Test", "02:11:22:33:44:55").unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let options = ExchangeOptions {
            answers: Answers::Playing,
            ..ExchangeOptions::tunnel(Order::AuthFirst, true)
        };
        let phone = tokio::spawn(run_exchange(phone_io, identity, options, tx));
        let mut hu = HeadUnit::connect(hu_io).await;
        hu.expect(0xaa00).await;
        hu.send(0xaa01, vec![Param::new(0, vec![1])]).await;
        hu.expect(0xaa02).await;
        hu.send(0xaa03, vec![Param::new(0, vec![1])]).await;
        hu.expect(0xaa05).await;
        hu.expect(0x1d00).await;
        hu.send(0x1d01, vec![Param::new(0, iap2::encode_string("HU"))])
            .await;
        hu.expect(0x1d02).await;
        (hu, phone)
    }

    #[tokio::test(start_paused = true)]
    async fn repeats_now_playing_over_the_tunnel_until_stopped() {
        let (mut hu, phone) = playing_tunnel().await;
        hu.send(0x5000, vec![]).await;
        let t0 = Instant::now();
        let first = hu.expect(0x5001).await;
        let ids: Vec<u16> = first.params.iter().map(|p| p.id).collect();
        assert_eq!(ids, [0, 1]);
        assert_eq!(first.params[1].data[..5], [0, 5, 0, 0, 1]);
        for n in 1..=2u32 {
            let repeat = hu.expect(0x5001).await;
            assert_eq!(Instant::now() - t0, Duration::from_secs(n.into()));
            let playback = iap2::decode_group(&repeat.params[0].data).unwrap();
            assert_eq!(playback, vec![Param::new(1, (n * 1000).to_be_bytes())]);
        }
        hu.send(0x5002, vec![]).await;
        assert!(
            tokio::time::timeout(Duration::from_secs(5), hu.next())
                .await
                .is_err()
        );

        drop(hu);
        assert!(phone.await.unwrap().is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn sends_accepted_device_updates_after_the_tunnel_exchange() {
        let (phone_io, hu_io) = tokio::io::duplex(1 << 16);
        let identity = PhoneIdentity::new("Test", "02:11:22:33:44:55").unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let options = ExchangeOptions {
            answers: Answers::Stopped,
            ..ExchangeOptions::tunnel(Order::IdentificationFirst, true)
        };
        let phone = tokio::spawn(run_exchange(phone_io, identity, options, tx));
        let mut hu = HeadUnit::connect(hu_io).await;
        hu.expect(0x1d00).await;
        let accepted: Vec<u8> = [0x4e0e_u16, 0x4e09, 0x4300]
            .iter()
            .flat_map(|id| id.to_be_bytes())
            .collect();
        hu.send(0x1d01, vec![Param::new(7, accepted)]).await;
        hu.expect(0x1d02).await;
        hu.expect(0xaa00).await;
        hu.send(0xaa01, vec![Param::new(0, vec![1])]).await;
        hu.expect(0xaa02).await;
        hu.send(0xaa03, vec![Param::new(0, vec![1])]).await;
        hu.expect(0xaa05).await;
        hu.expect(0x4e09).await;
        let transport = hu.expect(0x4e0e).await;
        assert_eq!(
            iap2::decode_string(&transport.params[0].data).unwrap(),
            "02:11:22:33:44:55"
        );
        assert_eq!(transport.params[1].id, 1);
        assert!(
            tokio::time::timeout(Duration::from_secs(5), hu.next())
                .await
                .is_err()
        );
        drop(hu);
        assert!(phone.await.unwrap().is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn closing_the_tunnel_ends_the_repeats() {
        let (mut hu, phone) = playing_tunnel().await;
        hu.send(0x5000, vec![]).await;
        hu.expect(0x5001).await;
        hu.expect(0x5001).await;
        drop(hu);
        assert!(phone.await.unwrap().is_ok());
    }
}
