//! WebSocket messages over TCP, Unix sockets and TLS with random pieces,
//! fragments, pings and dropped operations. Accepted messages arrive once,
//! complete and in order.

mod wire;

use ritsu::io::{AsyncRead, AsyncWrite, Stream, UnixStream};
use ritsu::Runtime;
use ritsu_stress::adapter::{admit, join, Handle, CONSTRUCTORS};
use ritsu_stress::chaos::{block_on, maybe};
use ritsu_stress::{note, stress, Rng};
use ritsu_ws::{
    handshake::{ClientRequest, ServerOptions},
    CloseCode, CloseFrame, Config, Error, Message, Receiver, Sender, WebSocket,
};
use std::{future::Future, io::ErrorKind, num::NonZeroUsize, time::Duration};
use wire::{listen, name, tls, Choppy};

fn go<F>(runtime: &Runtime, future: F) -> Handle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let mut future = Some(future);
    block_on(admit(&runtime.spawner(), move || future.take().unwrap()))
}
fn finish<T: Send + 'static>(handle: Handle<T>) -> T {
    block_on(join(handle)).expect("a task failed")
}

fn config(rng: &mut Rng) -> Config {
    Config {
        read_buffer: rng.range(1, 20_000),
        write_buffer: rng.range(1, 70_000),
        fragment_size: rng
            .chance(60)
            .then(|| NonZeroUsize::new(rng.range(1, 3000)).unwrap()),
        ping_interval: rng
            .chance(40)
            .then(|| Duration::from_micros(rng.range(100, 3000) as u64)),
        // Only a hang takes this long.
        close_timeout: Duration::from_secs(60),
        ..Config::default()
    }
}

fn message(rng: &mut Rng) -> Message {
    let len = match rng.below(5) {
        0 => rng.below(3),
        1 => rng.range(120, 130),
        2 => rng.range(65_500, 65_600),
        _ => rng.below(5000),
    };
    if rng.chance(50) {
        const LETTERS: [char; 5] = ['a', '\u{e9}', '\u{3042}', '\u{1f600}', '\0'];
        Message::Text((0..len / 2).map(|_| LETTERS[rng.below(5)]).collect())
    } else {
        Message::Binary((0..len).map(|_| rng.next_u64() as u8).collect())
    }
}

async fn open<S: AsyncRead + AsyncWrite>(
    client: S,
    server: S,
    configs: (Config, Config),
) -> (WebSocket<S>, WebSocket<S>) {
    let request = ClientRequest::new("localhost", "/chat").protocol("one");
    let options = ServerOptions {
        protocols: vec!["one".into()],
        ..ServerOptions::default()
    };
    let accepting = async {
        let mut server = ritsu_ws::accept(server, &options, configs.1).await?;
        // See `accept_delivers_its_answer`.
        server.get_mut().flush().await?;
        Ok(server)
    };
    let connecting = ritsu_ws::connect(client, &request, configs.0);
    let (client, server) = ritsu::future::try_join(connecting, accepting)
        .await
        .unwrap();
    assert_eq!(
        (client.protocol(), server.protocol()),
        (Some("one"), Some("one"))
    );
    (client, server)
}

async fn tcp() -> (Stream, Stream) {
    let (listener, address) = listen();
    loop {
        match Stream::connect(address).await {
            Ok(client) => return (client, listener.accept().await.unwrap().0),
            // Loopback connections use up local ports.
            Err(error) if error.kind() == ErrorKind::AddrNotAvailable => {
                ritsu::io::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => panic!("{error}"),
        }
    }
}

const END: &str = "that was all";

/// Send messages, some of them in vain, and return the accepted ones.
async fn speak<W: AsyncWrite>(mut rng: Rng, mut sender: Sender<W>) -> (Sender<W>, Vec<Message>) {
    let mut accepted = Vec::new();
    for _ in 0..rng.range(1, 25) {
        let message = message(&mut rng);
        let before = sender.accepted();
        let result = match rng.below(3) {
            0 => {
                sender.ready().await.unwrap();
                sender.queue(&message).unwrap();
                maybe(&mut rng, sender.flush()).await
            }
            _ => maybe(&mut rng, sender.send(&message)).await,
        };
        let added = sender.accepted() - before;
        match result {
            Some(result) => {
                result.unwrap();
                assert_eq!(added, 1);
            }
            None => assert!(added <= 1),
        }
        if added == 1 {
            accepted.push(message);
        }
    }
    sender.send(END).await.unwrap();
    (sender, accepted)
}

/// Receive until the end mark, then close and wait for the peer.
async fn listen_to<R: AsyncRead, W: AsyncWrite>(
    mut rng: Rng,
    mut receiver: Receiver<R, W>,
) -> (Receiver<R, W>, Vec<Message>) {
    let mut messages = Vec::new();
    loop {
        if let Some(next) = maybe(&mut rng, receiver.recv()).await {
            match next.unwrap().expect("nobody closed yet") {
                Message::Text(text) if text == END => return (receiver, messages),
                message => messages.push(message),
            }
        }
    }
}

/// Both sides send at the same time, from tasks of their own.
fn chat<S, R, W>(rng: &mut Rng, pair: (S, S), split: fn(S) -> (R, W))
where
    S: AsyncRead + AsyncWrite + 'static,
    R: AsyncRead + 'static,
    W: AsyncWrite + 'static,
{
    let (runtime_name, make) = CONSTRUCTORS[rng.below(CONSTRUCTORS.len())];
    let runtime = make(rng.range(1, 3), 16).unwrap();
    let configs = (config(rng), config(rng));
    note(|| format!("Runtime::{runtime_name}, {configs:?}"));
    let (a, b) = (Choppy::new(pair.0, rng), Choppy::new(pair.1, rng));
    let sockets = block_on(open(a, b, configs));
    let mut tasks = Vec::new();
    for socket in [sockets.0, sockets.1] {
        let (receiver, sender) = socket.into_split(|stream| stream.divide(split));
        let speaking = go(&runtime, speak(rng.fork(), sender));
        tasks.push((go(&runtime, listen_to(rng.fork(), receiver)), speaking));
    }
    // A receiver must run while the other side still sends, so join in turn.
    let [left, right] = <[_; 2]>::try_from(tasks).ok().unwrap();
    let (mut left_receiver, left_got) = finish(left.0);
    let (mut right_receiver, right_got) = finish(right.0);
    let (left_sender, left_sent) = finish(left.1);
    let (right_sender, right_sent) = finish(right.1);
    assert!(left_got == right_sent, "messages changed");
    assert!(right_got == left_sent, "messages changed");
    note(|| "close".into());
    drop((left_sender, right_sender));
    let code = CloseCode::new(rng.range(3000, 4999) as u16).unwrap();
    let frame = CloseFrame::new(code, "enough").unwrap();
    let both = rng.chance(50);
    let expected = frame.clone();
    let near = go(&runtime, async move {
        left_receiver.close(frame).await.unwrap();
        left_receiver
    });
    let far = go(&runtime, async move {
        if both {
            right_receiver.close(None).await.unwrap();
        } else {
            assert_eq!(right_receiver.recv().await.unwrap(), None);
        }
        right_receiver.peer_close()
    });
    finish(near);
    assert_eq!(finish(far), Some(expected), "the close frame");
    runtime.shutdown();
}

#[test]
fn chat_over_unix_sockets() {
    stress("chat_over_unix_sockets", |rng| {
        chat(rng, UnixStream::pair().unwrap(), UnixStream::into_split);
    });
}

#[test]
fn chat_over_tcp() {
    stress("chat_over_tcp", |rng| {
        chat(rng, block_on(tcp()), Stream::into_split);
    });
}

fn reversed(message: &Message) -> Message {
    match message {
        Message::Text(text) => Message::Text(text.chars().rev().collect()),
        Message::Binary(data) => Message::Binary(data.iter().rev().copied().collect()),
    }
}

/// An undivided connection answers one message after another.
async fn questions<S: AsyncRead + AsyncWrite>(
    mut rng: Rng,
    client: WebSocket<S>,
    server: WebSocket<S>,
) {
    let mut dice = rng.fork();
    let ask = async {
        let mut socket = client;
        for number in 0..rng.range(1, 20) {
            let message = message(&mut rng);
            note(|| format!("question {number}"));
            let before = socket.accepted();
            let sent = maybe(&mut rng, socket.send(&message)).await;
            if let Some(result) = sent {
                result.unwrap();
            } else if socket.accepted() == before {
                continue;
            }
            let answer = loop {
                if let Some(answer) = maybe(&mut rng, socket.recv()).await {
                    break answer.unwrap().expect("the server does not close");
                }
            };
            assert!(answer == reversed(&message), "the answer to {number}");
        }
        while maybe(&mut rng, socket.close(None))
            .await
            .map(Result::unwrap)
            .is_none()
        {}
        assert!(matches!(socket.send("late").await, Err(Error::Closed)));
    };
    let reply = async {
        let mut socket = server;
        loop {
            let Some(next) = maybe(&mut dice, socket.recv()).await else {
                continue;
            };
            let Some(message) = next.unwrap() else { break };
            let answer = reversed(&message);
            let before = socket.accepted();
            while maybe(&mut dice, socket.send(&answer))
                .await
                .map(Result::unwrap)
                .is_none()
            {
                if socket.accepted() > before {
                    // The next receive sends the rest.
                    break;
                }
            }
        }
        // TLS may still hold the close frame.
        if let Err(error) = socket.into_inner().close_write().await {
            // The client got it and has gone.
            let gone = [ErrorKind::BrokenPipe, ErrorKind::ConnectionReset];
            assert!(gone.contains(&error.kind()), "{error}");
        }
    };
    ritsu::future::join(ask, reply).await;
}

#[test]
fn questions_over_tcp_and_tls() {
    stress("questions_over_tcp_and_tls", |rng| {
        let secure = rng.chance(50);
        let configs = (config(rng), config(rng));
        note(|| format!("secure {secure}, {configs:?}"));
        block_on(async {
            let (a, b) = tcp().await;
            let (a, b) = (Choppy::new(a, rng), Choppy::new(b, rng));
            if secure {
                let (connector, acceptor) = tls();
                let (a, b) =
                    ritsu::future::try_join(connector.connect(name(), a), acceptor.accept(b))
                        .await
                        .unwrap();
                let (client, server) = open(a, b, configs).await;
                questions(rng.fork(), client, server).await;
            } else {
                let (client, server) = open(a, b, configs).await;
                questions(rng.fork(), client, server).await;
            }
        });
    });
}

/// A stream with a buffer of its own, which only a flush empties. TLS behaves
/// like this while its socket does not take more.
struct Lazy(UnixStream, Vec<u8>);
impl AsyncRead for Lazy {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> std::io::Result<usize> {
        self.flush().await?;
        self.0.read(dst).await
    }
}
impl AsyncWrite for Lazy {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> std::io::Result<usize> {
        self.1.extend(src);
        Ok(src.len())
    }
    async fn flush(&mut self) -> std::io::Result<()> {
        while !self.1.is_empty() {
            let count = self.0.write(&self.1).await?;
            self.1.drain(..count);
        }
        Ok(())
    }
}

/// The answer to the upgrade request must leave the server before `accept`
/// returns, because the caller may wait for something else next.
#[test]
#[ignore = "bug: ritsu_ws::accept does not flush the stream"]
fn accept_delivers_its_answer() {
    let (client, server) = UnixStream::pair().unwrap();
    let request = ClientRequest::new("localhost", "/");
    let options = ServerOptions::default();
    let both = ritsu::future::try_join(
        ritsu_ws::connect(Lazy(client, Vec::new()), &request, Config::default()),
        ritsu_ws::accept(Lazy(server, Vec::new()), &options, Config::default()),
    );
    let result = block_on(ritsu::io::timeout(Duration::from_secs(5), both));
    assert!(result.is_ok(), "the client never got the answer");
}
