//! Count server calls on established TCP connections. No timing or HTTP parser.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

const REPLY: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

#[test]
fn pending_drop_then_into_std() {
    use rustix::event::{poll, PollFd, PollFlags};
    use std::future::Future;
    use std::task::{Context, Waker};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    for prefetch in [false, true] {
        let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut driver = listener.accept().unwrap().0;
        let mut socket = ritsu::io::TcpStream::from_std(driver.try_clone().unwrap()).unwrap();
        let mut caller = [0];
        let mut pending = Box::pin(socket.read(&mut caller));
        assert!(pending
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        peer.write_all(b"AB").unwrap();
        peer.shutdown(std::net::Shutdown::Write).unwrap();
        if prefetch {
            // Negative control: model a completed receive before the caller polls again.
            let timeout = rustix::time::Timespec {
                tv_sec: 5,
                tv_nsec: 0,
            };
            let mut fds = [PollFd::new(&driver, PollFlags::IN)];
            assert_eq!(poll(&mut fds, Some(&timeout)).unwrap(), 1);
            let mut slot = [0];
            driver.read_exact(&mut slot).unwrap();
            assert_eq!(&slot, b"A");
        }
        drop(pending);
        assert_eq!(caller, [0]);
        let mut raw = socket.into_std().unwrap();
        raw.set_nonblocking(false).unwrap();
        raw.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut remaining = Vec::new();
        raw.read_to_end(&mut remaining).unwrap();
        assert_eq!(remaining, if prefetch { &b"B"[..] } else { &b"AB"[..] });
        println!(
            "prefetch={prefetch} bytes left on descriptor={}",
            remaining.len()
        );
    }
}

#[derive(Default)]
struct Counts {
    waits: usize,
    reads: usize,
    sends: usize,
    copies: usize,
    bytes: usize,
}

impl Counts {
    fn reply(&mut self, mut socket: &TcpStream, expected: &[u8], input: &[u8], staged: bool) {
        let mut caller = [0; 64];
        let received = if staged {
            caller[..input.len()].copy_from_slice(input);
            self.copies += 1;
            self.bytes += input.len();
            &caller[..input.len()]
        } else {
            input
        };
        assert_eq!(received, expected);
        self.sends += 1;
        assert_eq!(socket.write(REPLY).unwrap(), REPLY.len());
    }

    fn receive(&mut self, mut socket: &TcpStream, expected: &[u8], staged: bool) {
        let mut buf = [0; 64];
        self.reads += 1;
        let n = socket.read(&mut buf).unwrap();
        self.reply(socket, expected, &buf[..n], staged);
    }
}

fn waves(peers: &mut [TcpStream], staged: bool, mut turn: impl FnMut(&[String], &mut Counts)) {
    let n = peers.len();
    for round in 0..2 {
        let requests: Vec<_> = peers
            .iter_mut()
            .enumerate()
            .map(|(i, peer)| {
                let request = format!("GET /{round}/{i:03} HTTP/1.1\r\nHost: x\r\n\r\n");
                peer.write_all(request.as_bytes()).unwrap();
                request
            })
            .collect();
        let mut counts = Counts::default();
        turn(&requests, &mut counts);
        for peer in &mut *peers {
            let mut buf = [0; REPLY.len()];
            peer.read_exact(&mut buf).unwrap();
            assert_eq!(buf, REPLY);
        }
        let Counts {
            waits,
            reads,
            sends,
            copies,
            bytes,
        } = counts;
        let ring = cfg!(target_os = "linux") && staged;
        assert_eq!(reads, if ring { 0 } else { n });
        assert_eq!(sends, n);
        assert_eq!(copies, if staged { n } else { 0 });
        assert_eq!(bytes, copies * requests[0].len());
        let calls = waits + reads + sends;
        println!(
            "linux={} staged={staged} n={n} round={round} waits={waits} reads={reads} \
             sends={sends} calls/reply={} copies={copies} copied_bytes={bytes}",
            cfg!(target_os = "linux"),
            calls as f64 / n as f64
        );
    }
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "portable TCP copy control needs 514 descriptors"
)]
fn small_replies() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("RITSU_REQUIRE_URING").is_none() {
        eprintln!("Set RITSU_REQUIRE_URING=1 on Linux 6.0+ for the strict multishot probe");
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    for n in [1, 16, 256] {
        let mut peers = Vec::new();
        let mut sockets = Vec::new();
        for _ in 0..n {
            let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let socket = listener.accept().unwrap().0;
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket.set_nonblocking(cfg!(target_os = "linux")).unwrap();
            peers.push(peer);
            sockets.push(socket);
        }
        #[cfg(target_os = "linux")]
        {
            linux::ready(&sockets, &mut peers);
            linux::multishot(&sockets, peers);
        }
        // Portable control: real data movement, but both paths use ordinary reads.
        #[cfg(not(target_os = "linux"))]
        for staged in [false, true] {
            waves(&mut peers, staged, |requests, counts| {
                for (socket, request) in sockets.iter().zip(requests) {
                    counts.receive(socket, request.as_bytes(), staged);
                }
            });
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use io_uring::{cqueue, opcode, types, IoUring};
    use rustix::{buffer::spare_capacity, event::epoll};
    use std::{mem::ManuallyDrop, os::fd::AsRawFd};

    pub(super) fn ready(sockets: &[TcpStream], peers: &mut [TcpStream]) {
        let ep = epoll::create(epoll::CreateFlags::CLOEXEC).unwrap();
        for (i, socket) in sockets.iter().enumerate() {
            let data = epoll::EventData::new_u64(i as u64);
            epoll::add(
                &ep,
                socket,
                data,
                epoll::EventFlags::IN | epoll::EventFlags::ET,
            )
            .unwrap();
        }
        let mut events = Vec::with_capacity(sockets.len());
        waves(peers, false, |requests, counts| {
            let mut seen = vec![false; sockets.len()];
            while counts.sends < sockets.len() {
                counts.waits += 1;
                let timeout = rustix::time::Timespec {
                    tv_sec: 5,
                    tv_nsec: 0,
                };
                epoll::wait(&ep, spare_capacity(&mut events), Some(&timeout)).unwrap();
                assert!(!events.is_empty());
                for event in events.drain(..) {
                    let i = event.data.u64() as usize;
                    assert!(!std::mem::replace(&mut seen[i], true));
                    counts.receive(&sockets[i], requests[i].as_bytes(), false);
                }
            }
        });
    }

    // Linux io_uring_buf ABI. Only entry zero carries the producer tail.
    #[repr(C)]
    struct Entry {
        addr: u64,
        len: u32,
        id: u16,
        tail: u16,
    }
    const SLOTS: usize = 1024; // Two waves plus EOF, never republish a buffer.
    #[repr(C, align(65536))]
    struct Provided([Entry; SLOTS]);

    pub(super) fn multishot(sockets: &[TcpStream], mut peers: Vec<TcpStream>) {
        let mut ring = IoUring::new(256).unwrap();
        // Retain both allocations even on panic: closing a ring isn't a completion.
        let mut data = ManuallyDrop::new(vec![[0u8; 64]; SLOTS]);
        let base = data.as_mut_ptr();
        let provided = ManuallyDrop::new(Box::new(Provided(std::array::from_fn(|i| Entry {
            addr: base.wrapping_add(i) as u64,
            len: 64,
            id: i as u16,
            tail: if i == 0 { SLOTS as u16 } else { 0 },
        }))));
        // SAFETY: page aligned, initialized before registration, unchanged until unregister.
        unsafe {
            ring.submitter()
                .register_buf_ring(provided.0.as_ptr() as u64, SLOTS as u16, 1)
        }
        .unwrap();
        for (i, socket) in sockets.iter().enumerate() {
            let op = opcode::RecvMulti::new(types::Fd(socket.as_raw_fd()), 1)
                .build()
                .user_data(i as u64);
            // SAFETY: sockets outlive the turns; the kernel selects only from group 1.
            unsafe { ring.submission().push(&op) }.unwrap();
        }
        assert_eq!(ring.submit().unwrap(), sockets.len());
        let mut used = [false; SLOTS];
        let mut turn = |requests: &[String], counts: &mut Counts| {
            let mut seen = vec![false; sockets.len()];
            for _ in sockets {
                if ring.completion().is_empty() {
                    counts.waits += 1;
                    let timeout = types::Timespec::new().sec(5);
                    ring.submitter()
                        .submit_with_args(1, &types::SubmitArgs::new().timespec(&timeout))
                        .unwrap();
                }
                let cqe = ring.completion().next().unwrap();
                let i = cqe.user_data() as usize;
                assert!(!std::mem::replace(&mut seen[i], true));
                assert!(cqe.result() >= 0, "receive failed: {cqe:?}");
                assert_eq!(cqueue::more(cqe.flags()), !requests.is_empty());
                if requests.is_empty() {
                    assert_eq!(cqe.result(), 0);
                    continue;
                }
                let id = cqueue::buffer_select(cqe.flags()).unwrap() as usize;
                assert!(!std::mem::replace(&mut used[id], true));
                // SAFETY: acquire of the CQE returns this whole non-incremental slot once.
                let buf = unsafe { &*base.add(id) };
                counts.reply(
                    &sockets[i],
                    requests[i].as_bytes(),
                    &buf[..cqe.result() as usize],
                    true,
                );
            }
        };
        waves(&mut peers, true, &mut turn);
        drop(peers);
        turn(&[], &mut Counts::default()); // Require a terminal EOF for every SQE.
        ring.submitter().unregister_buf_ring(1).unwrap();
        drop(ManuallyDrop::into_inner(provided));
        drop(ManuallyDrop::into_inner(data));
    }
}
