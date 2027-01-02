use super::*;
#[path = "acceptance.rs"]
pub(super) mod acceptance;
#[path = "peer_tests.rs"]
mod peer;
#[path = "../../tests/common/replay.rs"]
mod replay;
#[path = "../../../ritsu-check/src/rng.rs"]
mod rng;
#[path = "schedules.rs"]
mod schedules;
use std::{io, task::Waker};

pub(super) struct Socket {
    pub(super) input: VecDeque<u8>,
    pub(super) out: Vec<u8>,
    read: usize,
    write: usize,
    flush: bool,
    flushed_bytes: usize,
    /// The peer closes once it has seen the end of the output.
    ended: bool,
    pause_read: bool,
    read_over: bool,
    reads: usize,
    positive_reads: usize,
    writes: usize,
    vectors: usize,
    fail_write: bool,
    write_zero: bool,
    write_over: bool,
    interrupt: bool,
    interrupt_read: bool,
    fail_flush: bool,
}
impl Default for Socket {
    fn default() -> Self {
        Self {
            input: frame::PREFACE.iter().copied().collect(),
            out: vec![],
            read: PAGE,
            write: PAGE + 9,
            flush: true,
            flushed_bytes: 0,
            ended: false,
            pause_read: false,
            read_over: false,
            reads: 0,
            positive_reads: 0,
            writes: 0,
            vectors: 0,
            fail_write: false,
            write_zero: false,
            write_over: false,
            interrupt: false,
            interrupt_read: false,
            fail_flush: false,
        }
    }
}
impl Socket {
    pub(super) fn frame(&mut self, ty: u8, flags: u8, id: u32, b: &[u8]) {
        self.input.extend(&(b.len() as u32).to_be_bytes()[1..]);
        self.input.extend([ty, flags]);
        self.input.extend(id.to_be_bytes());
        self.input.extend(b);
    }
    pub(super) fn frames(&self) -> Vec<(u8, u8, u32, &[u8])> {
        let mut b = &self.out[..];
        let mut frames = vec![];
        while !b.is_empty() {
            let n = u32::from_be_bytes([0, b[0], b[1], b[2]]) as usize;
            frames.push((
                b[3],
                b[4],
                u32::from_be_bytes(b[5..9].try_into().unwrap()),
                &b[9..9 + n],
            ));
            b = &b[9 + n..];
        }
        frames
    }
}
impl PollRead for Socket {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        self.reads += 1;
        if self.interrupt_read {
            return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
        }
        if std::mem::take(&mut self.pause_read) {
            return Poll::Pending;
        }
        if self.read_over {
            return Poll::Ready(Ok(dst.len() + 1));
        }
        let n = self.read.min(dst.len()).min(self.input.len());
        if self.ended && self.input.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if n == 0 {
            return Poll::Pending;
        }
        self.positive_reads += 1;
        for (d, b) in dst.iter_mut().zip(self.input.drain(..n)) {
            *d = b
        }
        Poll::Ready(Ok(n))
    }
}
impl PollWrite for Socket {
    fn poll_write(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.writes += 1;
        if self.interrupt {
            return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
        }
        if self.fail_write {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        if self.write_zero {
            return Poll::Ready(Ok(0));
        }
        if self.write_over {
            return Poll::Ready(Ok(src.len() + 1));
        }
        if self.write == 0 {
            return Poll::Pending;
        }
        let n = self.write.min(src.len());
        self.out.extend(&src[..n]);
        Poll::Ready(Ok(n))
    }
    fn poll_write_vectored(
        &mut self,
        s: &mut PollState,
        c: &mut Context<'_>,
        v: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.vectors += 1;
        if self.write_over {
            return Poll::Ready(Ok(v.iter().map(|part| part.len()).sum::<usize>() + 1));
        }
        let mut n = std::task::ready!(self.poll_write(s, c, &v[0]))?;
        if self.write_zero {
            return Poll::Ready(Ok(0));
        }
        for part in &v[1..] {
            let take = part.len().min(self.write - n);
            self.out.extend_from_slice(&part[..take]);
            n += take;
        }
        Poll::Ready(Ok(n))
    }
    fn poll_flush(&mut self, _: &mut PollState, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.fail_flush {
            Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
        } else if self.flush {
            self.flushed_bytes = self.out.len();
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }
    fn poll_close_write(&mut self, _: &mut PollState, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.ended = true;
        Poll::Ready(Ok(()))
    }
}
fn cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

#[test]
fn connection_limit_applies_at_admission_and_on_growth() {
    use mail::{Budget, Server, BASE, MIB};
    use std::sync::{atomic::Ordering::Relaxed, Arc};

    let server = Arc::new(Server::default());
    let budget = Budget::new(server.clone()).unwrap();
    let _hold = budget.reserve(16 * MIB - BASE, false).unwrap();
    assert!(budget.reserve(1, false).is_none());
    assert_eq!(server.0.load(Relaxed), 16 * MIB);

    // Only the HTTP/1 caller of the shared admission check has configurable buffers.
    let mut limits = ritsu_http_proto::Limits::default();
    let base = Budget::http1(server.clone(), limits)
        .unwrap()
        .used
        .load(Relaxed);
    limits.start_line += 16 * MIB - base;
    assert!(Budget::http1(server.clone(), limits).is_some());
    limits.start_line += 1;
    assert!(Budget::http1(server.clone(), limits).is_none());
    assert_eq!(server.0.load(Relaxed), 16 * MIB);
}

#[test]
fn an_oversized_read_count_does_not_advance_the_wire_cursor() {
    let mut wire = Wire::new(Socket {
        read_over: true,
        ..Socket::default()
    });
    wire.next_header = true;
    assert_eq!(wire.read(&mut cx(), 0), Err(Error::Cancel));
    assert_eq!((wire.pos, wire.end), (0, 0));

    wire.incoming = Some((1, 0, 16, 8));
    let mut header = [0; 9];
    assert_eq!(
        wire.read_into(&mut cx(), 0, &mut header),
        Err(Error::Cancel)
    );
    assert_eq!((wire.pos, wire.end), (0, 0));
    assert_eq!(header, [0; 9]);
}

#[test]
fn prefetched_updates_keep_the_split_data_header_out_of_codec_scratch() {
    let mut wire = Wire::new(Socket::default());
    wire.io.frame(4, 0, 0, &[]);
    wire.read(&mut cx(), 0).unwrap();
    wire.next(0).unwrap().unwrap();
    wire.next_header = true;
    for stream in [0, 1] {
        wire.io.frame(8, 0, stream, &1u32.to_be_bytes());
    }
    wire.io.frame(0, 1, 1, &[42; PAGE]);
    wire.read(&mut cx(), 0).unwrap();
    for _ in 0..2 {
        wire.next(0).unwrap().unwrap();
    }
    assert!(wire.next(0).unwrap().is_none());
    assert_eq!(wire.header_prefix, 8);
    let input = std::mem::take(&mut wire.io.input);
    wire.read(&mut cx(), 0).unwrap();
    assert_eq!(wire.header_prefix, 8);
    wire.io.input = input;
    wire.read(&mut cx(), 0).unwrap();
    assert!(wire.next(0).unwrap().is_none());
    assert_eq!(wire.incoming, Some((1, 1, PAGE, 0)));
    wire.read(&mut cx(), 0).unwrap();
    let f = wire.next(0).unwrap().unwrap();
    assert_eq!(f.payload, frame::Payload::Data(&[42; PAGE]));
}

#[test]
fn a_zero_write_ends_the_connection_without_retry() {
    let mut w = Wire::new(Socket {
        write_zero: true,
        ..Socket::default()
    });
    assert!(matches!(
        w.write(&mut cx(), &mut Streams::new(1)),
        Err(Error::Cancel)
    ));
    assert_eq!(w.io.writes, 1);
    assert!(w.io.out.is_empty());
}

#[test]
fn a_write_count_beyond_the_output_ends_the_connection() {
    let mut w = Wire::new(Socket {
        write_over: true,
        ..Socket::default()
    });
    assert!(matches!(
        w.write(&mut cx(), &mut Streams::new(1)),
        Err(Error::Cancel)
    ));
    assert_eq!(w.io.writes, 1);
}

#[test]
fn a_vectored_write_count_beyond_the_output_is_rejected() {
    let mut socket = Socket {
        write_over: true,
        ..Socket::default()
    };
    let mut state = PollState::new();
    let mut context = cx();
    let mut writer = Writer(&mut socket, &mut state, &mut context);
    assert_eq!(
        output::Transport::write(&mut writer, [b"a", b"b", b"c", b"", b""]),
        Err(())
    );
    assert_eq!(socket.vectors, 1);
}

#[test]
fn d5_short_io_and_stalled_writer() {
    for write in [0, 1] {
        let mut w = Wire::new(Socket {
            read: 1,
            write,
            ..Socket::default()
        });
        let mut s = Streams::new(1);
        w.io.frame(4, 0, 0, &[]);
        w.io.frame(6, 0, 0, b"12345678");
        let expected = w.codec.pending().to_vec();
        for _ in 0..50 {
            w.read(&mut cx(), 0).unwrap();
            if let Some(f) = w.next(0).unwrap() {
                let (a, _) = s.receive(f, true).unwrap();
                match a {
                    Action::Ack => w.controls.push_back(Action::Ack),
                    Action::Pong(b) => w.controls.push_back(Action::Pong(b)),
                    _ => panic!(),
                }
            }
            w.write(&mut cx(), &mut s).unwrap();
            w.flush(&mut cx(), &mut s, false).unwrap();
        }
        assert_eq!(w.controls.len(), 2);
        if write == 0 {
            assert!(w.io.out.is_empty());
            assert_eq!(s.tick(30000), Err(FULL));
        } else {
            assert_eq!(w.io.out, expected);
            assert!(w.control(&mut s));
            assert_eq!(s.tick(10000), Err(Error::SettingsTimeout));
        }
    }
}

#[test]
fn d7_fatal_input_keeps_suffix_and_tries_goaway_once() {
    let mut w = Wire::new(Socket::default());
    let mut s = Streams::new(1);
    w.write(&mut cx(), &mut s).unwrap();
    w.io.frame(6, 0, 0, b"12345678");
    w.io.frame(4, 0, 0, &[]);
    w.read(&mut cx(), 0).unwrap();
    let e = w.next(0).unwrap_err();
    assert_eq!(e, Error::Protocol);
    for _ in 0..2 {
        w.fail(&mut cx(), 0, e);
        assert!(w.read(&mut cx(), 1).is_err());
        assert!(w.next(1).is_err());
    }
    assert_eq!(w.end - w.pos, 17);
    assert_eq!(w.io.reads, 1);
    assert_eq!(w.io.frames().len(), 2);
    assert_eq!(w.io.frames()[1].0, 7);
}

#[test]
fn interrupted_write_and_short_final_goaway_keep_the_exact_suffix() {
    let mut w = Wire::new(Socket::default());
    let mut s = Streams::new(1);
    let initial = w.codec.pending().to_vec();
    w.io.write = 3;
    assert!(w.write(&mut cx(), &mut s).unwrap().is_some());
    w.io.interrupt = true;
    assert!(matches!(w.write(&mut cx(), &mut s), Err(Error::Cancel)));
    assert_eq!(w.codec.pending(), &initial[3..]);
    assert_eq!(w.io.out, &initial[..3]);
    assert_eq!(w.flushed, 0);

    let mut w = Wire::new(Socket::default());
    assert!(w.write(&mut cx(), &mut s).unwrap().is_some());
    w.io.write = 4;
    w.fail(&mut cx(), 0, Error::Protocol);
    let mut expected = initial;
    expected.extend([0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!([w.io.out.as_slice(), w.codec.pending()].concat(), expected);
    assert_eq!(w.pending(), 13);
    w.fail(&mut cx(), 0, Error::Protocol);
    assert_eq!(w.io.writes, 2);
}

#[test]
fn interrupted_input_leaves_the_preface_and_its_deadline_in_place() {
    let mut w = Wire::new(Socket::default());
    w.io.frame(4, 0, 0, &[]);
    w.io.interrupt_read = true;
    w.read(&mut cx(), 0).unwrap();
    assert!(w.next(0).unwrap().is_none());
    assert_eq!(w.io.reads, 1);
    assert_eq!(w.deadline(), 10000);
    w.io.interrupt_read = false;
    w.read(&mut cx(), 1).unwrap();
    assert!(w.next(1).unwrap().is_some());
}

#[test]
fn d8_preface_partial_frame_and_idle() {
    for limit in [3, 34, 33] {
        let mut w = Wire::new(Socket {
            read: limit,
            ..Socket::default()
        });
        w.io.frame(4, 0, 0, &[]);
        w.io.frame(6, 0, 0, b"12345678");
        w.read(&mut cx(), 0).unwrap();
        while w.next(0).unwrap().is_some() {}
        let end = if limit == 33 { 60000 } else { 10000 };
        w.io.input.clear();
        w.read(&mut cx(), end - 1).unwrap();
        let expected = if limit == 33 { Error::NoError } else { FULL };
        assert_eq!(w.read(&mut cx(), end), Err(expected));
    }
}

/// The two stored inputs of an old connection reach the final cut, one by the reply to
/// the PING and one by the end of the round trip.
#[test]
fn stored_inputs_reach_both_ends_of_the_round_trip() {
    for data in [
        &include_bytes!("../../../../fuzz/corpus/h2_driver/aged_answered")[..],
        include_bytes!("../../../../fuzz/corpus/h2_driver/aged_silent"),
    ] {
        let reached = peer::exercise(data).0;
        assert!(reached.contains_key("cut by age"), "{reached:?}");
    }
}

/// The fuzz target h2_driver on stored and changed inputs.
#[test]
fn scripted_peers_see_only_legal_output() {
    let mut total = std::collections::BTreeMap::<_, usize>::new();
    replay::replay("h2_driver", 3000, |data| {
        for (what, n) in peer::exercise(data).0 {
            *total.entry(what).or_default() += n;
        }
    });
    println!("{total:?}");
    // The inputs still reach what they are for.
    for what in [
        "blocked",
        "confirmed",
        "echoed",
        "errors",
        "full",
        "interim",
        "late",
        "refusals",
        "resets",
        "retired",
        "cut by age",
        "trailers",
    ] {
        assert!(total.contains_key(what), "no {what} in {total:?}");
    }
}
