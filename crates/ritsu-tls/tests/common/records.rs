//! An established stream against a rustls peer whose records arrive in pieces,
//! late, damaged or cut off. Shared by a test and /fuzz.
use super::common::{name, run, Authority};
use ritsu::io::{AsyncRead, AsyncWrite, PollRead, PollState};
use ritsu_tls::{rustls, Acceptor, Connector, TlsStream};
use rustls::{
    client::Resumption, version, ClientConfig, ClientConnection, Connection, ServerConfig,
    ServerConnection, SupportedProtocolVersion,
};
use std::{
    collections::VecDeque,
    future::poll_fn,
    io::{self, Read, Write},
    sync::{Arc, LazyLock, Mutex},
    task::{Context, Poll, Waker},
};

/// Enough for several batches of records in each direction.
const MOST: usize = 256 * 1024;

/// After this many reads or writes that direction moves all there is at once, and
/// after this much plaintext a read takes a whole record. One byte at a time, a short
/// input could cost millions of calls.
const SHORT: usize = 10_000;

/// rustls refuses the next key update after this many without data in between.
const UPDATES: u8 = 32;

type Configs = (Arc<ClientConfig>, Arc<ServerConfig>);

/// Made once. Without resumption, no input depends on an earlier one.
static CONFIGS: LazyLock<[Configs; 2]> = LazyLock::new(|| {
    let ca = Authority::new();
    [&version::TLS13, &version::TLS12].map(|version: &'static SupportedProtocolVersion| {
        let provider = ritsu_tls::crypto_provider();
        let mut client = ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[version])
            .unwrap()
            .with_root_certificates(ca.roots())
            .with_no_client_auth();
        client.resumption = Resumption::disabled();
        let (chain, key) = ca.identity("localhost");
        let server = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[version])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .unwrap();
        (Arc::new(client), Arc::new(server))
    })
});

/// What happens to the next bytes that the peer sends.
enum Harm {
    Flip { at: usize, bit: u8 },
    Cut(usize),
}

struct Peer {
    conn: Connection,
    tls13: bool,
    /// Operations that the peer has not carried out yet.
    script: VecDeque<u8>,
    /// Bytes of each read. Zero suspends it once.
    sizes: Vec<u8>,
    turn: usize,
    suspended: bool,
    write_size: usize,
    writes: usize,
    harm: Option<Harm>,
    wire: VecDeque<u8>,
    ended: bool,
    waiting: Option<Waker>,
    /// Plaintext sent and received by the peer.
    sent: Vec<u8>,
    got: Vec<u8>,
    /// The plaintext before a record that did not arrive as it was sent.
    harmed: Option<usize>,
    cut: bool,
    closed: bool,
    refused: Option<rustls::Error>,
    /// The other side has announced its end.
    left: bool,
    /// TLS 1.3 key updates since the last plaintext.
    updates: u8,
    /// More key updates arrived without data in between than rustls accepts.
    flooded: bool,
}

impl Peer {
    /// Pass on what the connection wants to send.
    fn flush(&mut self, before: usize) {
        let mut out = Vec::new();
        while self.conn.wants_write() {
            self.conn.write_tls(&mut out).unwrap();
        }
        if out.is_empty() {
            return;
        }
        match self.harm.take() {
            Some(Harm::Flip { at, bit }) => {
                let (whole, at) = authenticated(&out, at % out.len(), self.tls13);
                out[at] ^= 1 << (bit & 7);
                // rustls fills every record but the last one.
                self.harmed = Some(self.sent.len().min(before + (whole << 14)));
            }
            Some(Harm::Cut(count)) => {
                out.truncate(out.len().saturating_sub(count));
                self.cut = true;
                self.ended = true;
            }
            None => (),
        }
        self.wire.extend(out);
    }

    /// Carry out the next operation. The end of the script ends the stream.
    fn act(&mut self) {
        let before = self.sent.len();
        let Some(operation) = self.script.pop_front() else {
            self.ended = true;
            return;
        };
        let mut next = || self.script.pop_front().unwrap_or(0);
        let mut update = false;
        match operation & 7 {
            kind @ 0..=2 => {
                let count = usize::from(next()) * [1, 64, 257][usize::from(kind)];
                let count = count.min(MOST - self.sent.len());
                // Shows loss, repetition and another order.
                let text = (before..before + count).map(|n| (n * 31 + (n >> 8)) as u8);
                let text: Vec<u8> = text.collect();
                self.conn.writer().write_all(&text).unwrap();
                self.sent.extend(text);
                if count > 0 {
                    self.updates = 0;
                }
            }
            // TLS 1.2 has no such message.
            3 => update = self.conn.refresh_traffic_keys().is_ok() && self.tls13,
            4 => {
                let at = usize::from(next()) * 256 + usize::from(next());
                self.harm = Some(Harm::Flip { at, bit: next() });
            }
            5 => self.harm = Some(Harm::Cut(1 + usize::from(next()))),
            // A record that someone else has put into the stream.
            6 => {
                let kind = 20 + (next() & 3);
                let count = next() & 31;
                let text: Vec<u8> = (0..count).map(|_| next()).collect();
                self.wire.extend([kind, 3, 3, 0, count]);
                self.wire.extend(text);
                self.harmed = Some(before);
            }
            _ => {
                self.conn.send_close_notify();
                self.closed = true;
            }
        }
        self.flush(before);
        // A cut update does not arrive.
        if update && !self.cut {
            self.updates += 1;
            self.flooded = self.updates > UPDATES;
        }
        self.ended |= self.closed || self.harmed.is_some() || self.flooded;
    }

    fn receive(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() && self.refused.is_none() {
            self.conn.read_tls(&mut bytes).unwrap();
            match self.conn.process_new_packets() {
                Ok(state) => self.left |= state.peer_has_closed(),
                Err(error) => self.refused = Some(error),
            }
            // Without more plaintext this reports WouldBlock.
            let _ = self.conn.reader().read_to_end(&mut self.got);
        }
        self.flush(self.sent.len());
        self.ended |= self.refused.is_some();
        if let Some(waker) = self.waiting.take() {
            waker.wake();
        }
    }
}

/// A position that the peer has to notice: RFC 8446 section 5.1 says that the
/// version of a record must be ignored. rustls 0.23 also overlooks another outer
/// type of an encrypted TLS 1.3 record, because it authenticates the constant 23
/// of section 5.2 instead of the received byte. The real type is encrypted.
/// Avoid only these. Also returns the number of whole records before it.
fn authenticated(records: &[u8], at: usize, tls13: bool) -> (usize, usize) {
    let (mut whole, mut start) = (0, 0);
    loop {
        let length = usize::from(records[start + 3]) * 256 + usize::from(records[start + 4]);
        let end = start + 5 + length;
        if at < end {
            let ignored = match at - start {
                0 => tls13 && records[start] == 23,
                offset => offset < 3,
            };
            return (whole, if ignored { start + 3 } else { at });
        }
        whole += 1;
        start = end;
    }
}

pub struct Reader(Arc<Mutex<Peer>>);
pub struct Writer(Arc<Mutex<Peer>>);

impl PollRead for Reader {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let mut peer = self.0.lock().unwrap();
        let size = match peer.sizes.as_slice() {
            [] => usize::MAX,
            _ if peer.turn >= SHORT => usize::MAX,
            sizes => usize::from(sizes[peer.turn % sizes.len()]),
        };
        if size == 0 && !peer.suspended {
            peer.suspended = true;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        while peer.wire.is_empty() && !peer.ended {
            if !peer.conn.is_handshaking() {
                peer.act();
                continue;
            }
            let before = peer.sent.len();
            peer.flush(before);
            if peer.wire.is_empty() {
                // A damaged length can leave both sides waiting for the rest.
                if peer.harmed.is_some() {
                    peer.ended = true;
                } else {
                    peer.waiting = Some(cx.waker().clone());
                    return Poll::Pending;
                }
            }
        }
        peer.turn += 1;
        peer.suspended = false;
        let count = dst.len().min(size.max(1)).min(peer.wire.len());
        for (slot, byte) in dst.iter_mut().zip(peer.wire.drain(..count)) {
            *slot = byte;
        }
        Poll::Ready(Ok(count))
    }
}

impl AsyncRead for Reader {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let mut state = PollState::new();
        poll_fn(|cx| self.poll_read(&mut state, cx, dst)).await
    }
}

impl AsyncWrite for Writer {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        let count = {
            let mut peer = self.0.lock().unwrap();
            peer.writes += 1;
            if peer.writes > SHORT {
                peer.write_size = usize::MAX;
            }
            let count = src.len().min(peer.write_size);
            peer.receive(&src[..count]);
            count
        };
        // Bytes may have moved before a write suspends.
        ritsu::coop::yield_now().await;
        Ok(count)
    }
    async fn close_write(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Stream = TlsStream<(Reader, Writer)>;

async fn read(stream: &mut Stream, polled: bool, dst: &mut [u8]) -> io::Result<usize> {
    if !polled {
        return stream.read(dst).await;
    }
    let mut state = PollState::new();
    poll_fn(|cx| stream.poll_read(&mut state, cx, dst)).await
}

/// The first byte chooses the role, the version, damage during the handshake,
/// polled or dropped operations and the number of sizes that follow the next
/// byte, which limits writes. The rest are operations of the peer. Returns what
/// happened.
pub fn exercise(data: &[u8]) -> Vec<&'static str> {
    let [first, writes, rest @ ..] = data else {
        return Vec::new();
    };
    let bit = |n: u8| first >> n & 1 != 0;
    let (client, polled, cancel, harm) = (bit(0), bit(2), bit(3), bit(4));
    let (sizes, script) = rest.split_at(usize::from(first >> 5).min(rest.len()));
    let mut script: VecDeque<u8> = script.iter().copied().collect();
    let (client_config, server_config) = CONFIGS[usize::from(bit(1))].clone();

    let conn = if client {
        ServerConnection::new(server_config.clone()).unwrap().into()
    } else {
        let config = client_config.clone();
        let conn = ClientConnection::new(config, name("localhost")).unwrap();
        Connection::from(conn)
    };
    let mut next = || usize::from(script.pop_front().unwrap_or(0));
    let harm = harm.then(|| Harm::Flip {
        at: next() * 256 + next(),
        bit: next() as u8,
    });
    let damaged = harm.is_some();
    let peer = Arc::new(Mutex::new(Peer {
        conn,
        tls13: !bit(1),
        script,
        sizes: sizes.to_vec(),
        turn: 0,
        suspended: false,
        write_size: 1 + 64 * usize::from(*writes),
        writes: 0,
        harm,
        wire: VecDeque::new(),
        ended: false,
        waiting: None,
        sent: Vec::new(),
        got: Vec::new(),
        harmed: None,
        cut: false,
        closed: false,
        refused: None,
        left: false,
        updates: 0,
        flooded: false,
    }));

    let halves = (Reader(peer.clone()), Writer(peer.clone()));
    let mut seen = Vec::new();
    let mut received = Vec::new();
    run(async {
        let stream = if client {
            let connector = Connector::new(client_config);
            connector.connect(name("localhost"), halves).await
        } else {
            Acceptor::new(server_config).accept(halves).await
        };
        if damaged {
            assert!(stream.is_err(), "a damaged handshake was completed");
            seen.push("no handshake");
            return;
        }
        let mut stream = stream.unwrap();
        let mut piece = vec![0; 1 + 128 * usize::from(sizes.first().copied().unwrap_or(255))];
        let mut mute = false;
        let end = loop {
            if received.len() >= SHORT && piece.len() < 1 << 14 {
                piece.resize(1 << 14, 0);
            }
            match finish!(cancel, read(&mut stream, polled, &mut piece)) {
                Ok(0) => break Ok(()),
                Ok(count) => {
                    received.extend_from_slice(&piece[..count]);
                    let mut rest = &piece[..count];
                    let echoed: io::Result<()> = async {
                        while !rest.is_empty() && !mute {
                            let count = finish!(cancel, stream.write(rest))?;
                            rest = &rest[count..];
                        }
                        finish!(cancel, stream.flush())
                    }
                    .await;
                    // A read can find a damaged record behind the plaintext that it
                    // returns. Then only writes fail before the next read.
                    if let Err(error) = echoed {
                        let peer = peer.lock().unwrap();
                        let expected = peer.harmed.is_some() || peer.flooded;
                        assert!(expected, "a write failed with {error:?}");
                        mute = true;
                    }
                }
                Err(error) => break Err(error),
            }
        };
        let again = stream.read(&mut piece).await;
        assert_eq!(end.is_ok(), matches!(again, Ok(0)), "{again:?}");
        assert_eq!(end.is_err(), again.is_err(), "{again:?}");

        {
            let peer = peer.lock().unwrap();
            // Damage is answered with an alert, and nothing else is refused.
            let alert = matches!(peer.refused, Some(rustls::Error::AlertReceived(_)));
            let fine = peer.refused.is_none() || (alert && peer.harmed.is_some());
            assert!(fine, "{:?}", peer.refused);
            assert!(peer.sent.starts_with(&received), "other plaintext");
            assert!(received.starts_with(&peer.got), "another echo");
            assert!(mute || peer.got.len() == received.len(), "a lost echo");
            let kind = end.as_ref().map_err(io::Error::kind);
            if let Some(before) = peer.harmed {
                // A damaged length can also ask for more than there is.
                let expected = [io::ErrorKind::InvalidData, io::ErrorKind::UnexpectedEof];
                assert!(kind.is_err_and(|kind| expected.contains(&kind)), "{end:?}");
                assert_eq!(received.len(), before, "plaintext of a damaged record");
                seen.push("damaged");
            } else if peer.flooded {
                assert_eq!(kind, Err(io::ErrorKind::InvalidData));
                assert_eq!(received.len(), peer.sent.len(), "lost plaintext");
                seen.push("key updates");
            } else if peer.cut || !peer.closed {
                assert_eq!(kind, Err(io::ErrorKind::UnexpectedEof));
                assert!(peer.cut || received.len() == peer.sent.len());
                seen.push(if peer.cut { "cut" } else { "truncated" });
            } else {
                assert_eq!(kind, Ok(&()));
                assert_eq!(received.len(), peer.sent.len(), "lost plaintext");
                seen.push("closed");
            }
            seen.extend((!received.is_empty()).then_some("echo"));
        }
        if end.is_ok() {
            finish!(cancel, stream.shutdown()).unwrap();
            assert!(peer.lock().unwrap().left, "no close_notify");
        }
    });
    seen
}
