// Count at the transport boundary, below record packing on the TLS path.
use super::*;
use crate::tls;
use mail::{block, Piece, MIB};
use ritsu::{
    coop::yield_now,
    future::join,
    io::{AsyncRead as Read, AsyncWrite as Write},
};
use std::{
    borrow::Cow,
    future::Future,
    pin::pin,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Mutex,
    },
};

#[derive(Debug, Default)]
struct Counts {
    writes: usize,
    bytes: usize,
    reads: usize,
    empty: usize,
}

#[derive(Clone)]
struct Port(Arc<Mutex<(Pipe, Counts)>>);

impl PollRead for Port {
    fn poll_read(
        &mut self,
        s: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let (pipe, counts) = &mut *self.0.lock().unwrap();
        let result = pipe.poll_read(s, cx, dst);
        counts.reads += 1;
        counts.empty += usize::from(result.is_pending());
        result
    }
}
impl PollWrite for Port {
    fn poll_write(
        &mut self,
        s: &mut PollState,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_write_vectored(s, cx, &[io::IoSlice::new(src)])
    }
    fn poll_write_vectored(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
        src: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let (pipe, counts) = &mut *self.0.lock().unwrap();
        counts.writes += 1;
        let n = std::task::ready!(Pin::new(&mut pipe.0).poll_write_vectored(cx, src))?;
        counts.bytes += n;
        Poll::Ready(Ok(n))
    }
    fn poll_close_write(
        &mut self,
        _: &mut PollState,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        let (pipe, _) = &mut *self.0.lock().unwrap();
        Pin::new(&mut pipe.0).poll_shutdown(cx)
    }
}
impl Read for Port {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let mut s = PollState::new();
        poll_fn(|cx| self.poll_read(&mut s, cx, dst)).await
    }
}
impl Write for Port {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        let mut s = PollState::new();
        poll_fn(|cx| self.poll_write(&mut s, cx, src)).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
    async fn close_write(&mut self) -> io::Result<()> {
        let mut s = PollState::new();
        poll_fn(|cx| self.poll_close_write(&mut s, cx)).await
    }
}

async fn replay(
    spawner: ritsu::runtime::Spawner,
    mut peer: impl Read + Write,
    server: impl PollRead + PollWrite,
    port: Port,
    tls: bool,
) {
    let d = Driver::new(server, spawner, Arc::default(), 1).unwrap();
    let budget = d.budget.clone();
    let base = budget.used.load(Relaxed);
    let polls = Arc::new(AtomicUsize::new(0));
    let handler = {
        let polls = polls.clone();
        Arc::new(move |mut x: Endpoint| {
            let polls = polls.clone();
            async move {
                let mut reply = pin!(async {
                    let size = if x.request.target() == "/bulk" { MIB } else { 64 };
                    assert_eq!(x.read(&mut [0]).await?, 0);
                    x.started = true;
                    let head = block(Some((Status::OK, Some(size as u64))), &Headers::new())?;
                    x.send(true, false, &head).await?;
                    static BODY: [u8; MIB] = [42; MIB];
                    for chunk in BODY[..size].chunks(65536) {
                        x.body(Piece::Keep(Cow::Borrowed(chunk)), false).await?;
                    }
                    x.send(false, true, &[]).await
                });
                poll_fn(|cx| {
                    polls.fetch_add(1, Relaxed);
                    reply.as_mut().poll(cx)
                })
                .await
            }
        })
    };
    let mut driver = pin!(d.run(
        Clock::default(),
        CancellationToken::new(),
        ServeConfig::default(),
        handler
    ));
    let mut input = tests::Socket::default();
    input.frame(4, 0, 0, &[0, 4, 0, 16, 0, 0]);
    input.frame(8, 0, 0, &(MIB as u32).to_be_bytes());
    for (id, size) in [(1, 64), (3, 64), (5, MIB)] {
        if id == 3 {
            input.frame(4, 1, 0, &[]);
        }
        input.frame(
            1,
            5,
            id,
            if size == MIB {
                b"\x82\x86\x04\x05/bulk\x01\x01x"
            } else {
                b"\x82\x86\x84\x01\x01x"
            },
        );
        port.0.lock().unwrap().1 = Counts::default();
        polls.store(0, Relaxed);
        let before = budget.locks.load(Relaxed);
        let bytes = input.input.drain(..).collect::<Vec<_>>();
        assert_eq!(peer.write(&bytes).await.unwrap(), bytes.len());
        peer.flush().await.unwrap();
        let mut turns = 0;
        poll_fn(|cx| {
            turns += 1;
            assert!(driver.as_mut().poll(cx).is_pending());
            if polls.load(Relaxed) > 0 && budget.used.load(Relaxed) == base {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        let counts = std::mem::take(&mut port.0.lock().unwrap().1);
        let locks = budget.locks.load(Relaxed) - before;
        let handler = polls.load(Relaxed);
        eprintln!("tls={tls} size={size} {counts:?} bytes/write={} handler={handler} driver={turns} locks={locks}", counts.bytes / counts.writes);
        if id != 1 {
            assert_eq!(counts.writes, if size == MIB { 34 } else { 1 });
            if size == 64 {
                assert!(handler <= 2 && turns <= 4 && locks <= 12);
            }
        }
        let mut out = tests::Socket::default();
        let mut buf = [0; 16384];
        let mut pos = 0;
        'receive: loop {
            let n = peer.read(&mut buf).await.unwrap();
            assert!(n > 0);
            out.out.extend_from_slice(&buf[..n]);
            while out.out.len() >= pos + 9 {
                let b = &out.out[pos..];
                let len = 9 + u32::from_be_bytes([0, b[0], b[1], b[2]]) as usize;
                if b.len() < len {
                    break;
                }
                pos += len;
                if b[3] == 0 && b[4] == 1 {
                    break 'receive;
                }
            }
        }
        let frames = out.frames();
        assert_eq!(frames.last().unwrap(), &(0, 1, id, &[][..]));
        assert_eq!(
            frames
                .iter()
                .filter(|f| f.0 == 0)
                .flat_map(|f| f.3)
                .copied()
                .collect::<Vec<_>>(),
            vec![42; size]
        );
        yield_now().await;
    }
}

#[test]
fn warm_download_counts() {
    let rt = Runtime::new(1, 64).unwrap();
    // The driver and handler must take turns on the same worker.
    let spawner = rt.spawner();
    let task = rt
        .spawn(async move {
            for encrypted in [false, true] {
                let (a, b) = duplex(2 * MIB);
                let port = |io| Port(Arc::new(Mutex::new((Pipe(io), Counts::default()))));
                let (peer, server) = (port(a), port(b));
                if encrypted {
                    let ca = tls::Authority::new();
                    let (client, stream) = join(
                        tls::connector(&ca, &["h2"])
                            .connect(tls::name("localhost"), (peer.clone(), peer)),
                        tls::acceptor(&ca, &["h2"]).accept((server.clone(), server.clone())),
                    )
                    .await;
                    replay(
                        spawner.clone(),
                        client.unwrap(),
                        stream.unwrap(),
                        server,
                        true,
                    )
                    .await;
                } else {
                    replay(spawner.clone(), peer, server.clone(), server, false).await;
                }
            }
        })
        .unwrap();
    rt.block_on(ritsu::time::timeout(Duration::from_secs(10), task))
        .unwrap()
        .unwrap();
}
