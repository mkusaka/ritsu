use super::*;
use crate::h2::{
    frame::{Codec, PREFACE},
    settings::Peer,
};
use alloc::vec;
use proptest::prelude::*;
use std::{eprintln, mem::size_of};

fn event(stream: u32, flags: u8, payload: Payload<'_>) -> Frame<'_> {
    let len = match payload {
        Payload::Data(b) => b.len(),
        _ => 0,
    };
    Frame {
        stream,
        flags,
        payload,
        len,
    }
}

impl Streams {
    fn feed<'a>(&mut self, id: u32, flags: u8, payload: Payload<'a>) -> Result<Action<'a>, Error> {
        self.process(event(id, flags, payload), true, &mut None, |_, _, _| {
            Ok((None, None))
        })
    }
    fn open(&mut self, id: u32, end: bool) -> Key {
        let key = self.key(id);
        assert_eq!(
            self.feed(id, 4 + u8::from(end), Payload::Headers(&[])),
            Ok(Action::Open(key, end))
        );
        key
    }
    fn settings(&mut self, values: &[u32]) -> Result<Action<'static>, Error> {
        let bytes: Vec<_> = values
            .iter()
            .flat_map(|v| [0, 4].into_iter().chain(v.to_be_bytes()))
            .collect();
        let change = crate::h2::settings::apply(&mut Peer::default(), &bytes, false).unwrap();
        assert_eq!(self.feed(0, 0, Payload::Settings(change))?, Action::Ack);
        self.control_sent();
        Ok(Action::Ack)
    }
}

#[test]
fn layout() {
    eprintln!(
        "stream {} connection {} codec {}",
        size_of::<Stream>(),
        size_of::<Streams>(),
        size_of::<Codec>()
    );
    assert!(size_of::<Stream>() <= 144 && size_of::<Streams>() <= 384);
}

#[test]
fn live_storage_starts_small_and_stops_at_the_stream_limit() {
    let mut s = Streams::new(1);
    let first = s.open(1, false);
    assert_eq!((s.live.capacity(), s.order.capacity()), (16, 16));
    s.cancel(first).unwrap();
    s.control_sent();
    for id in (3..=201).step_by(2) {
        s.open(id, false);
        let capacity = match s.live.len() {
            1..=16 => 16,
            17..=32 => 32,
            33..=64 => 64,
            _ => MAX,
        };
        assert_eq!(
            (s.live.capacity(), s.order.capacity()),
            (capacity, capacity)
        );
    }
    assert_eq!(
        s.feed(203, 4, Payload::Headers(&[])),
        Ok(Action::Reset(203, Error::Refused))
    );
}

#[test]
fn sparse_ids_survive_swap_removal_and_slot_reuse() {
    let mut s = Streams::new(91);
    let keys: Vec<_> = (0..100).map(|n| s.open(1 + 200_000 * n, false)).collect();
    for n in 0..100 {
        let key = keys[(n * 37) % 100];
        assert!(s.queue(key, 1));
        assert_eq!(s.writable(key), 1);
        assert!(matches!(s.cancel(key), Ok(Action::Reset(..))));
        s.control_sent();
        assert_eq!(s.writable(key), 0);
        assert!(!s.queue(key, 1));
        if n % 2 == 0 {
            let replacement = s.open(20_000_001 + n as u32 * 2, false);
            assert!(s.queue(replacement, 2));
            assert_eq!(s.writable(replacement), 2);
            assert_eq!(s.grant(Some(key)), 0);
        }
        // Local reset credit refills with the simulated clock.
        assert_eq!(s.tick((n + 1) as u64 * 20), Ok(Action::None));
    }
}

#[test]
fn server_states_and_late_frames() {
    for id in [1, 2, 3] {
        for p in [
            Payload::Reset(0),
            Payload::WindowUpdate(3),
            Payload::Data(&[]),
        ] {
            assert_eq!(Streams::new(0).feed(id, 0, p), Err(Error::Protocol));
        }
    }
    let mut s = Streams::new(4);
    let k = s.open(3, false);
    assert_eq!(s.feed(1, 4, Payload::Headers(&[])), Ok(Action::None));
    assert!(s.commit(k, 0, true));
    assert!(!s.queue(k, 1));
    assert_eq!(
        s.feed(3, 1, Payload::Data(b"hi")),
        Ok(Action::Data(k, b"hi", true))
    );
    assert_eq!(s.consume(k, 2), 0);
    assert_eq!(s.feed(3, 0, Payload::Reset(0)), Ok(Action::None));
    assert_eq!(s.feed(3, 0, Payload::WindowUpdate(17)), Ok(Action::None));
    let k = s.open(5, true);
    assert_eq!(
        s.feed(5, 0, Payload::Data(b"!")),
        Ok(Action::Reset(5, Error::StreamClosed))
    );
    let next = s.open(7, false);
    assert!(!s.commit(k, 0, true));
    assert!(!s.commit(Streams::new(5).key(7), 0, true));
    assert_eq!(
        s.feed(7, 0, Payload::Reset(8)),
        Ok(Action::Cancelled(next, 8))
    );
    assert_eq!(s.cancel(next), Ok(Action::None));
    let last = s.open(LAST, false);
    assert!(s.commit(last, 0, true));
    assert_eq!(s.cancel(last), Ok(Action::Reset(LAST, Error::NoError)));
    assert_eq!(s.feed(LAST, 4, Payload::Headers(&[])), Ok(Action::None));
    assert!(s.live.is_empty());
}

#[test]
fn complete_headers_borrow_only_the_current_frame() {
    let mut s = Streams::new(1);
    let process = |s: &mut Streams, id, flags, payload, expected: &[u8]| {
        let complete = matches!(payload, Payload::Headers(_));
        s.process(event(id, flags, payload), true, &mut None, |_, block, _| {
            assert_eq!(block, expected);
            if complete {
                assert_eq!(block.as_ptr(), expected.as_ptr());
            }
            Ok((None, None))
        })
        .unwrap()
    };
    let first = [1, 2, 3];
    assert!(matches!(
        process(&mut s, 1, 5, Payload::Headers(&first), &first),
        Action::Open(..)
    ));
    assert_eq!(s.block.bytes.capacity(), 0);
    assert_eq!(
        process(&mut s, 3, 1, Payload::Headers(b"a"), b""),
        Action::None
    );
    assert!(matches!(
        process(&mut s, 3, 4, Payload::Continuation(b"b"), b"ab"),
        Action::Open(..)
    ));
    let next = [4, 5];
    assert!(matches!(
        process(&mut s, 5, 5, Payload::Headers(&next), &next),
        Action::Open(..)
    ));
    assert!(s.block.bytes.is_empty());
}

#[test]
fn goaway_refusal_and_decode_order() {
    let mut s = Streams::new(1);
    s.open(1, true);
    let mut decoded = 0;
    for id in [3, 3, 5, 5] {
        if id == 5 {
            assert_eq!(s.stop(), 1);
        }
        let a = s.process(
            event(id, 4, Payload::Headers(b"h")),
            false,
            &mut None,
            |_, _, _| {
                decoded += 1;
                Ok((None, None))
            },
        );
        assert_eq!(
            a,
            Ok(if decoded == 1 {
                Action::Reset(3, Error::Refused)
            } else {
                Action::None
            })
        );
    }
    assert_eq!(decoded, 4);
    assert_eq!(s.stop(), 1);
    assert_eq!(s.feed(5, 0, Payload::Data(b"abc")), Ok(Action::None));
    assert_eq!(s.grant(None), MIB - INITIAL + 3);
    for last in [LAST, 4, 4, 0] {
        assert_eq!(
            s.feed(0, 0, Payload::GoAway(last, 0, &[])),
            Ok(Action::GoAway(last, 0))
        );
    }
    assert_eq!(
        s.feed(0, 0, Payload::GoAway(2, 0, &[])),
        Err(Error::Protocol)
    );
    assert_eq!(
        s.process(
            event(5, 4, Payload::Headers(&[])),
            true,
            &mut None,
            |_, _, _| Err(Error::Compression)
        ),
        Err(Error::Compression)
    );
}

#[test]
fn maximum_padding_returns_all_256_octets_of_credit() {
    let mut c = Codec::new();
    c.receive(PREFACE).1.unwrap();
    c.receive(&[0, 0, 0, 4, 0, 0, 0, 0, 0]).1.unwrap();
    let mut s = Streams::new(1);
    let key = s.open(1, false);
    let mut wire = vec![0, 1, 1, 0, 8, 0, 0, 0, 1, 255, 42];
    wire.extend([0; 255]);
    let frame = c.receive(&wire).1.unwrap().unwrap();
    assert_eq!(frame.payload, Payload::Data(&[42]));
    s.receive(frame, true).unwrap();
    assert_eq!(s.grant(Some(key)), 256);
    s.cancel(key).unwrap();
    assert_eq!(s.grant(None), MIB - INITIAL + 257);
    assert_eq!(s.grant(None), 0);
}

#[test]
fn wire_padding_discard_and_replayed_consumption() {
    let mut c = Codec::new();
    let mut s = Streams::new(1);
    c.receive(PREFACE).1.unwrap();
    for b in [
        &[0, 0, 0, 4, 0, 0, 0, 0, 0][..],
        &[0, 0, 0, 1, 4, 0, 0, 0, 1],
        &[0, 0, 6, 0, 8, 0, 0, 0, 1, 2, 1, 2, 3, 0, 0],
    ] {
        s.process(
            c.receive(b).1.unwrap().unwrap(),
            true,
            &mut None,
            |_, _, _| Ok((None, Some(5))),
        )
        .unwrap();
    }
    let k = s.key(1);
    assert_eq!(s.live[0].receive.free, INITIAL - 6);
    assert_eq!(s.grant(Some(k)), 3);
    assert_eq!(s.consume(k, 2), 2);
    assert_eq!(
        s.feed(1, 0, Payload::Data(b"de")),
        Ok(Action::Data(k, b"de", false))
    );
    assert_eq!(s.consume(k, 2), 0);
    assert_eq!(s.consume(k, 6), 0);
    assert_eq!(s.grant(None), MIB - INITIAL + 5);
    assert_eq!(s.feed(1, 5, Payload::Headers(&[])), Ok(Action::Trailers(k)));
    assert_eq!(s.grant(Some(k)), 0);
    assert_eq!(s.cancel(k), Ok(Action::Reset(1, Error::Cancel)));
    assert_eq!(s.grant(None), 3);
    assert_eq!(s.grant(None), 0);
}

#[test]
fn unread_streams_can_fill_the_connection_until_one_retires() {
    let mut s = Streams::new(3);
    assert_eq!(s.grant(None), MIB - INITIAL);
    let chunk = [0; 16_384];
    for id in (1..32).step_by(2) {
        s.open(id, false);
        for _ in 0..3 {
            s.feed(id, 0, Payload::Data(&chunk)).unwrap();
        }
        s.feed(id, 0, Payload::Data(&chunk[..16_383])).unwrap();
    }
    let last = s.open(33, false);
    s.feed(33, 0, Payload::Data(&chunk[..16])).unwrap();
    s.open(35, false);
    assert_eq!(s.receive.free, 0);
    assert_eq!(s.grant_coalesced(None, true), 0);
    s.cancel(last).unwrap();
    assert_eq!(s.consume(last, 16), 0);
    assert_eq!(s.grant_coalesced(None, false), 16);
    assert_eq!(s.grant(None), 0);
    s.feed(35, 0, Payload::Data(&chunk[..16])).unwrap();
}

#[test]
fn coalescing_keeps_small_releases_until_a_stall_or_forced_grant() {
    let mut s = Streams::new(3);
    let k = s.open(1, false);
    assert_eq!(s.grant_coalesced(None, false), MIB - INITIAL);
    let chunk = [0; 16_384];
    for _ in 0..3 {
        s.feed(1, 0, Payload::Data(&chunk)).unwrap();
    }
    assert_eq!(s.consume(k, 1), 1);
    assert_eq!(s.grant_coalesced(Some(k), false), 0);
    s.feed(1, 0, Payload::Data(&chunk[..16_383])).unwrap();
    assert_eq!(s.grant_coalesced(Some(k), false), 1);
    assert_eq!(s.grant_coalesced(Some(k), false), 0);
    assert_eq!(s.grant_coalesced(None, false), 0);
    assert_eq!(s.grant_coalesced(None, true), 1);
    assert_eq!(s.consume(k, 32_768), 32_767);
    assert_eq!(s.grant_coalesced(Some(k), false), 0);
    assert_eq!(s.consume(k, 32_769), 1);
    assert_eq!(s.grant_coalesced(Some(k), false), 32_768);
    s.cancel(k).unwrap();
    assert_eq!(s.grant_coalesced(Some(k), true), 0);
    assert_eq!(s.grant_coalesced(None, true), INITIAL - 1);
}

// Prototype only: enlarge the opening connection grant, not the batching threshold.
fn upload_connection(window: u32) -> Streams {
    let mut s = Streams::new(0);
    s.receive.pending += window - MIB;
    assert_eq!(s.grant_coalesced(None, false), window - INITIAL);
    s
}

#[test]
fn unread_bodies_and_a_reading_sibling() {
    let full = MAX as u32 * INITIAL;
    let body = vec![0; INITIAL as usize];
    for (window, parked) in [(MIB, 17), (full, 17), (full, MAX - 1)] {
        let mut s = upload_connection(window);
        let reader = s.open(1, false);
        for i in 1..=parked {
            let id = 2 * i as u32 + 1;
            let key = s.open(id, false);
            let n = INITIAL.min(s.receive.free);
            for data in body[..n as usize].chunks(16_384) {
                assert_eq!(
                    s.feed(id, 0, Payload::Data(data)),
                    Ok(Action::Data(key, data, false))
                );
            }
        }
        let held = s.receive.held;
        assert_eq!(held, window.min(parked as u32 * INITIAL));
        assert_eq!(s.grant_coalesced(None, true), 0);
        assert_eq!(s.live[0].receive.free, INITIAL);
        let mut read = 0;
        for data in body.chunks(16_384).chain([&body[..1]]) {
            if s.receive.free == 0 {
                break;
            }
            assert!(s.receive.free >= data.len() as u32);
            assert_eq!(
                s.feed(1, 0, Payload::Data(data)),
                Ok(Action::Data(reader, data, false))
            );
            read += data.len() as u32;
            assert_eq!(s.consume(reader, read), data.len() as u32);
            s.grant_coalesced(Some(reader), false);
            s.grant_coalesced(None, false);
        }
        assert_eq!(read, if window == MIB { 0 } else { INITIAL + 1 });
        assert_eq!(s.receive.held, held);
        eprintln!("{parked} unread: held={held}, reader consumed {read} bytes");
    }
}

// Fill the 1 MiB connection window with 17 streams, the last holding 16 bytes.
fn holders(s: &mut Streams, whole: bool) {
    let body = vec![0; INITIAL as usize];
    for i in 0..17 {
        let id = 2 * i + 1;
        s.open(id, false);
        let n = INITIAL.min(s.receive.free);
        let mut chunks = body[..n as usize].chunks(16_384).peekable();
        while let Some(data) = chunks.next() {
            let end = u8::from(whole && chunks.peek().is_none());
            s.feed(id, end, Payload::Data(data)).unwrap();
        }
    }
    assert_eq!(s.receive.held, MIB);
}

fn cancellations(s: &mut Streams, now: u64) -> Vec<u32> {
    let mut reset = Vec::new();
    loop {
        match s.tick(now).unwrap() {
            Action::None => return reset,
            Action::Reset(id, Error::Cancel) => {
                reset.push(id);
                s.control_sent();
            }
            other => panic!("{other:?}"),
        }
    }
}

// Unfinished holders stall themselves. A sibling that waits for their credit does not,
// also when it was opened at the same instant.
#[test]
fn stalled_holders_are_reset_and_the_waiting_sibling_survives() {
    for opened in [0, 1_000] {
        let mut s = upload_connection(MIB);
        holders(&mut s, false);
        assert_eq!(s.tick(opened), Ok(Action::None));
        let reader = s.open(35, false);
        // The 17th holder has 16 bytes and waits for credit too.
        let reset = cancellations(&mut s, 30_000);
        assert_eq!(reset.len(), 16);
        assert!(!reset.contains(&reader.id), "{reset:?}");
        // Their bytes are the connection's credit again.
        assert!(s.grant_coalesced(None, true) > 0);
    }
}

// Whole uploads are not paced. With the connection used up and a sibling waiting, the
// oldest unread one goes, and no other.
#[test]
fn unread_whole_uploads_give_way_to_the_waiting_sibling() {
    // The sibling opens at the holders' instant or after it.
    for opened in [0, 1_000] {
        let mut s = upload_connection(MIB);
        holders(&mut s, true);
        s.tick(opened).unwrap();
        let reader = s.open(35, false);
        assert_eq!(s.deadline(PACE, PACE, u64::MAX), 30_000);
        assert_eq!(s.tick(29_999), Ok(Action::None));
        assert_eq!(cancellations(&mut s, 30_000), [1]);
        assert_eq!(s.grant_coalesced(None, false), INITIAL);
        assert_eq!(
            s.feed(35, 0, Payload::Data(b"x")),
            Ok(Action::Data(reader, b"x", false))
        );
    }
    // All open at one instant, the sibling first, and the bodies come later. It waits
    // from the moment the credit is gone, not from its opening.
    let mut s = upload_connection(MIB);
    let reader = s.open(1, false);
    for i in 1..=17 {
        s.open(2 * i + 1, false);
    }
    s.tick(10_000).unwrap();
    let body = vec![0; INITIAL as usize];
    for i in 1..=17 {
        let n = INITIAL.min(s.receive.free);
        let mut chunks = body[..n as usize].chunks(16_384).peekable();
        while let Some(data) = chunks.next() {
            let end = u8::from(chunks.peek().is_none());
            s.feed(2 * i + 1, end, Payload::Data(data)).unwrap();
        }
    }
    assert_eq!(cancellations(&mut s, 30_000), []);
    assert_eq!(cancellations(&mut s, 40_000), [3]);
    assert!(s.grant_coalesced(None, false) > 0);
    assert_eq!(
        s.feed(1, 0, Payload::Data(b"x")),
        Ok(Action::Data(reader, b"x", false))
    );
}

#[test]
fn a_slow_handler_keeps_its_body_while_the_connection_has_credit() {
    let mut s = upload_connection(MIB);
    let body = vec![0; INITIAL as usize];
    let mut first = None;
    // 16 whole uploads leave 16 bytes of connection credit.
    for i in 0..16 {
        let key = s.open(2 * i + 1, false);
        first.get_or_insert(key);
        let mut chunks = body.chunks(16_384).peekable();
        while let Some(data) = chunks.next() {
            let end = u8::from(chunks.peek().is_none());
            s.feed(2 * i + 1, end, Payload::Data(data)).unwrap();
        }
    }
    s.open(33, false);
    assert_eq!(s.receive.free, 16);
    for now in [30_000, 100_000, 299_999] {
        // The unfinished sibling is stalled by its own peer, and it alone.
        assert!(cancellations(&mut s, now).iter().all(|&id| id == 33));
    }
    assert_eq!(s.consume(first.unwrap(), 1), 1);
}

// A handler that reads late but steadily is never the one to go, whatever the peer
// does with the rest of the window.
#[test]
fn a_steadily_read_stream_is_not_cancelled_for_a_waiting_sibling() {
    let mut s = upload_connection(MIB);
    holders(&mut s, true);
    let read = Key {
        connection: 0,
        id: 1,
    };
    let (mut through, mut next) = (0, 35);
    let mut gone = Vec::new();
    for now in (29_000..300_000).step_by(29_000) {
        gone.extend(cancellations(&mut s, now));
        through += 1;
        assert_eq!(s.consume(read, through), 1);
        // The peer spends every byte of credit again on a stream of its own.
        s.grant(None);
        while s.receive.free != 0 {
            let n = s.receive.free.min(16_384) as usize;
            s.open(next, false);
            s.feed(next, 0, Payload::Data(&[0; 16_384][..n])).unwrap();
            next += 2;
        }
        s.open(next, false);
        next += 2;
    }
    gone.extend(cancellations(&mut s, 299_999));
    assert!(gone.contains(&3) && !gone.contains(&1), "{gone:?}");
}

#[test]
fn upload_window_update_counts() {
    let chunk = [0; 16_384];
    for count in [1, MAX] {
        for window in [MIB, MAX as u32 * INITIAL] {
            let mut s = upload_connection(window);
            let keys: Vec<_> = (0..count)
                .map(|i| s.open(2 * i as u32 + 1, false))
                .collect();
            let (mut connection, mut streams) = (1, 0);
            for through in (16_384..=MIB).step_by(chunk.len()) {
                for &key in &keys {
                    let end = through == MIB;
                    assert_eq!(
                        s.feed(key.id, u8::from(end), Payload::Data(&chunk)),
                        Ok(Action::Data(key, &chunk, end))
                    );
                    assert_eq!(s.consume(key, through), 16_384);
                    streams += usize::from(s.grant_coalesced(Some(key), false) != 0);
                    connection += usize::from(s.grant_coalesced(None, false) != 0);
                }
            }
            eprintln!(
                "window={window}, uploads={count}: connection={connection}, stream={streams}"
            );
            assert_eq!((connection, streams), (1 + 2 * count, 31 * count));
        }
    }
}

#[test]
fn cancel_during_trailers_releases_padded_data_once() {
    let mut s = Streams::new(3);
    let key = s.open(1, false);
    let sibling = s.open(3, false);
    assert_eq!(s.grant(None), MIB - INITIAL);
    let mut padded = event(1, 8, Payload::Data(b"abc"));
    padded.len = 259;
    assert_eq!(
        s.receive(padded, true).unwrap().0,
        Action::Data(key, b"abc", false)
    );
    assert_eq!(s.consume(key, 1), 1);
    assert_eq!(s.feed(1, 1, Payload::Headers(b"prefix")), Ok(Action::None));
    assert!(s.queue(key, 7));
    assert_eq!(s.cancel(key), Ok(Action::Reset(1, Error::Cancel)));
    assert_eq!(s.queued, 0);
    assert_eq!(s.consume(key, 3), 0);
    assert_eq!(s.grant(None), 259);
    assert_eq!(s.grant(None), 0);
    assert_eq!(
        s.feed(1, 4, Payload::Continuation(b"suffix")),
        Ok(Action::None)
    );
    assert_eq!(s.block.bytes, b"prefixsuffix");
    assert_eq!(s.feed(1, 1, Payload::Data(b"late")), Ok(Action::None));
    assert_eq!(s.grant(None), 4);
    assert!(!s.commit(key, 0, true));
    assert!(s.queue(sibling, 1));
}

#[test]
fn body_count_survives_window_replenishment_and_never_wraps() {
    let mut s = Streams::new(0);
    let k = s.open(1, false);
    s.grant(None);
    let chunk = [0; 16384];
    for i in 1..=64 {
        assert_eq!(
            s.feed(1, 0, Payload::Data(&chunk)),
            Ok(Action::Data(k, &chunk, false))
        );
        assert_eq!(s.consume(k, i * 16384), 16384);
        assert_eq!(s.grant(Some(k)), 16384);
        assert_eq!(s.grant(None), 16384);
    }
    // The reader has the application's limit. This one protects the offsets.
    s.live[0].received = u32::MAX - 1;
    assert_eq!(
        s.feed(1, 0, Payload::Data(b"x")),
        Ok(Action::Data(k, b"x", false))
    );
    assert_eq!(s.consume(k, u32::MAX), 1);
    assert_eq!(
        s.feed(1, 1, Payload::Data(b"x")),
        Ok(Action::Reset(1, Error::Cancel))
    );
}

#[test]
fn commit_requires_progress_and_an_exact_final_count() {
    let mut s = Streams::new(0);
    let k = s.open(1, true);
    assert!(s.queue(k, 16_385));
    for (n, end) in [(0, false), (16_385, false), (16_384, true)] {
        assert!(!s.commit(k, n, end));
    }
    assert!(s.commit(k, 16_384, false));
    assert!(!s.commit(k, 2, false));
    assert!(s.commit(k, 1, true));
    assert_eq!(s.send, i64::from(INITIAL - 16_385));
}

#[test]
fn window_scopes_and_settings_in_order() {
    let mut s = Streams::new(0);
    let k = s.open(1, false);
    assert!(s.queue(k, 4));
    assert!(s.commit(k, 4, false));
    s.settings(&[0]).unwrap();
    assert_eq!(s.live[0].send, -4);
    assert!(s.commit(k, 0, true));
    let k = s.open(3, true);
    assert!(s.queue(k, 4));
    assert!(!s.commit(k, 4, true));
    assert_eq!(s.send, INITIAL as i64 - 4);
    s.settings(&[10]).unwrap();
    assert_eq!(s.writable(k), 4);
    assert_eq!(
        s.feed(3, 0, Payload::WindowUpdate(LAST)),
        Ok(Action::Reset(3, Error::FlowControl))
    );
    s.open(5, false);
    s.feed(5, 0, Payload::WindowUpdate(1)).unwrap();
    assert_eq!(s.settings(&[LAST, 0]), Err(Error::FlowControl));
    let mut s = Streams::new(0);
    assert_eq!(
        s.feed(0, 0, Payload::WindowUpdate(LAST)),
        Err(Error::FlowControl)
    );
    for raised in [false, true] {
        let mut s = Streams::new(0);
        if raised {
            s.grant(None);
        }
        s.open(1, false);
        for n in [16384, 16384, 16384, 16383] {
            s.feed(1, 0, Payload::Data(&vec![1; n])).unwrap();
        }
        let a = s.feed(1, 0, Payload::Data(b"a"));
        if raised {
            assert_eq!(a, Ok(Action::Reset(1, Error::FlowControl)));
            assert_eq!(s.grant(None), 65536);
        } else {
            assert_eq!(a, Err(Error::FlowControl));
        }
    }
}

#[test]
fn continuation_limits_and_deadlines() {
    #[allow(dead_code)]
    mod fixtures {
        include!("../../../tests/common/field_budget_inputs.rs");
    }
    let pieces = fixtures::CONTINUATION_PIECES;
    let data = [0; 16384];
    let mut s = Streams::new(0);
    for id in [1, 3] {
        s.feed(id, 0, Payload::Headers(&data[..pieces[0]])).unwrap();
        for &len in &pieces[1..16] {
            s.feed(id, 0, Payload::Continuation(&data[..len])).unwrap();
        }
        assert!(matches!(
            s.feed(id, 4, Payload::Continuation(&[])),
            Ok(Action::Open(_, false))
        ));
    }
    for (count, bytes, age) in [(17, 0, 0), (16, 1, 0), (16, 0, 10_000)] {
        let mut s = Streams::new(0);
        s.tick(1).unwrap();
        s.feed(1, 0, Payload::Headers(&data[..pieces[0]])).unwrap();
        for &len in &pieces[1..count] {
            s.feed(1, 0, Payload::Continuation(&data[..len])).unwrap();
        }
        s.tick(10_000).unwrap();
        let a = if age > 0 {
            s.tick(1 + age)
        } else {
            s.feed(1, 4, Payload::Continuation(&[1][..bytes]))
        };
        assert_eq!(a, Err(Error::EnhanceYourCalm));
    }
}

#[test]
fn malformed_priority_never_resets_an_idle_or_retired_id() {
    use crate::h2::frame::Error::FrameSize;
    let bad = || Payload::StreamError(FrameSize);
    for id in [1, 2] {
        assert_eq!(Streams::new(0).feed(id, 0, bad()), Err(Error::FrameSize));
    }
    let mut s = Streams::new(0);
    s.open(1, false);
    assert_eq!(s.feed(1, 0, bad()), Ok(Action::Reset(1, Error::FrameSize)));
    assert_eq!(s.feed(1, 0, bad()), Ok(Action::None));
}

#[test]
fn priority_ids_and_active_bound() {
    let mut high = 0;
    assert!(rules::claim(&mut high, LAST));
    for id in [LAST + 1, LAST + 2] {
        assert!(!rules::claim(&mut high, id));
        assert_eq!(high, LAST);
    }
    for id in [2, LAST + 2] {
        assert_eq!(
            Streams::new(0).feed(0, 0, Payload::PriorityUpdate(id, &[])),
            Err(Error::Protocol)
        );
    }
    let mut s = Streams::new(0);
    for id in (1..200).step_by(2) {
        s.feed(0, 0, Payload::PriorityUpdate(id, &[])).unwrap();
    }
    s.feed(0, 0, Payload::PriorityUpdate(1, &[])).unwrap();
    s.open(3, false);
    s.feed(0, 0, Payload::PriorityUpdate(3, &[])).unwrap();
    assert_eq!(s.idle.len(), 98);
    s.feed(0, 0, Payload::PriorityUpdate(LAST, &[])).unwrap();
    assert_eq!(
        s.feed(0, 0, Payload::PriorityUpdate(203, &[])),
        Err(Error::Protocol)
    );
    let mut s = Streams::new(0);
    for id in (1..200).step_by(2) {
        s.open(id, true);
    }
    assert_eq!(
        s.feed(201, 4, Payload::Headers(&[])),
        Ok(Action::Reset(201, Error::Refused))
    );
    assert_eq!(s.live.len(), 100);
}

#[test]
fn discarded_upload_needs_reset_and_control_capacity() {
    for controls in [false, true] {
        let mut s = Streams::new(0);
        if controls {
            for _ in 0..128 {
                s.control().unwrap();
            }
        } else {
            for id in (1..128).step_by(2) {
                let key = s.open(id, false);
                s.cancel(key).unwrap();
                s.control_sent();
            }
        }
        let key = s.open(129, false);
        s.feed(129, 0, Payload::Data(b"x")).unwrap();
        assert_eq!(s.discard_data(key), Err(Error::EnhanceYourCalm));
    }
}

#[test]
fn resets_ack_and_control_budgets() {
    for local in [false, true] {
        let mut s = Streams::new(0);
        for id in (1..130).step_by(2) {
            let k = s.open(id, false);
            let a = if local {
                s.cancel(k)
            } else {
                s.feed(id, 0, Payload::Reset(0))
            };
            assert_eq!(a.is_ok(), id < 129);
        }
    }
    let mut s = Streams::new(0);
    for i in 0..8 {
        s.tick(i * 1000).unwrap();
        for _ in 0..16 {
            assert_eq!(
                s.feed(0, 0, Payload::Ping([1; 8])),
                Ok(Action::Pong([1; 8]))
            );
        }
    }
    s.tick(8000).unwrap();
    assert_eq!(s.feed(0, 1, Payload::Ping([1; 8])), Ok(Action::None));
    assert_eq!(
        s.feed(0, 0, Payload::Ping([1; 8])),
        Err(Error::EnhanceYourCalm)
    );
    let mut s = Streams::new(0);
    s.settings_written();
    s.tick(9999).unwrap();
    s.feed(0, 1, Payload::SettingsAck).unwrap();
    s.settings_written();
    assert_eq!(s.tick(19998), Ok(Action::None));
    assert_eq!(s.tick(19999), Err(Error::SettingsTimeout));
}

#[test]
fn charged_events_share_their_wire_buckets() {
    for limit in [8, 16, 256, 4096] {
        for refill in [false, true] {
            let mut s = Streams::new(0);
            s.open(1, false);
            for i in 0..=limit {
                if i == 4096 {
                    assert_eq!(s.feed(0, 0, Payload::WindowUpdate(256)), Ok(Action::None));
                }
                if i == limit && refill {
                    s.tick(1000).unwrap();
                }
                let a = match (limit, i % 3) {
                    (8, 0) => s.settings(&[INITIAL]),
                    (8, _) => s.feed(0, 1, Payload::SettingsAck),
                    (16, _) => s.feed(0, (i % 2) as u8, Payload::Ping([0; 8])),
                    (256, 0) => s.feed(1, 0, Payload::Priority),
                    (256, _) => s.feed(0, 0, Payload::PriorityUpdate(3, &[])),
                    (_, 0) => s.feed(1, 0, Payload::Data(b"")),
                    (_, 1) => s.feed(0, 0, Payload::WindowUpdate(255)),
                    _ => s.feed(1, 0, Payload::Skipped(0xff)),
                };
                assert_eq!(
                    a.err(),
                    (i == limit && !refill).then_some(Error::EnhanceYourCalm)
                );
            }
        }
    }
}

#[test]
fn discarded_frames_have_a_budget() {
    // A block for no live stream still costs a full HPACK decode.
    for stopped in [false, true] {
        let mut s = Streams::new(0);
        let live = s.open(1, false);
        // The newest stream is closed.
        s.open(3, false);
        s.feed(3, 0, Payload::Reset(0)).unwrap();
        if stopped {
            s.stop();
        }
        let late = |i: u32| if stopped { 5 + 2 * i } else { 3 };
        for i in 0..256 {
            assert_eq!(s.feed(late(i), 4, Payload::Headers(&[])), Ok(Action::None));
        }
        assert_eq!(
            s.feed(1, 5, Payload::Headers(&[])),
            Ok(Action::Trailers(live))
        );
        assert_eq!(
            s.feed(late(256), 4, Payload::Headers(&[])),
            Err(Error::EnhanceYourCalm)
        );
    }
    for last in [Payload::Data(&[]), Payload::GoAway(LAST, 0, &[])] {
        let mut s = Streams::new(0);
        let live = s.open(3, false);
        for _ in 0..2048 {
            s.feed(1, 1, Payload::Data(&[])).unwrap();
            s.feed(0, 0, Payload::GoAway(LAST, 0, &[])).unwrap();
        }
        // The empty end of a live stream is ordinary traffic.
        assert_eq!(
            s.feed(3, 1, Payload::Data(&[])),
            Ok(Action::Data(live, &[], true))
        );
        let id = u32::from(matches!(last, Payload::Data(_)));
        assert_eq!(s.feed(id, 1, last), Err(Error::EnhanceYourCalm));
    }
}

#[test]
fn deadlines_start_at_open_and_first_queued_byte() {
    let mut s = Streams::new(0);
    s.tick(1).unwrap();
    s.open(1, true);
    assert_eq!(s.tick(300_000), Ok(Action::None));
    assert_eq!(s.tick(300_001), Ok(Action::Reset(1, Error::Cancel)));

    for blocked in [false, true] {
        let mut s = Streams::new(0);
        if blocked {
            let k = s.open(1, true);
            assert!(s.queue(k, INITIAL));
            for n in [16384, 16384, 16384, 16383] {
                assert!(s.commit(k, n, n == 16383));
            }
        }
        let k = s.open(3, true);
        s.tick(30_000).unwrap();
        assert!(s.queue(k, 1));
        assert_eq!(s.tick(59_999), Ok(Action::None));
        assert!(s.queue(k, 1));
        let expired = if blocked {
            Err(Error::EnhanceYourCalm)
        } else {
            Ok(Action::Reset(3, Error::Cancel))
        };
        assert_eq!(s.tick(60_000), expired);
    }
}

#[test]
fn stalled_stream_sibling_connection_and_socket() {
    let mut s = Streams::new(0);
    s.settings(&[0]).unwrap();
    let a = s.open(1, true);
    let b = s.open(3, true);
    assert!(s.queue(a, 65536) && !s.queue(a, 1));
    assert!(s.queue(b, 1));
    s.feed(3, 0, Payload::WindowUpdate(1)).unwrap();
    assert!(s.commit(b, 1, true));
    s.tick(29999).unwrap();
    s.feed(1, 0, Payload::WindowUpdate(1)).unwrap();
    assert!(s.commit(a, 1, false));
    assert_eq!(s.tick(30000), Ok(Action::Reset(1, Error::Cancel)));
    assert_eq!(s.queued, 0);
    s.written(0, true);
    s.tick(59999).unwrap();
    s.written(7200, true);
    s.tick(60000).unwrap();
    assert_eq!(s.tick(60001), Err(Error::EnhanceYourCalm));
    let mut s = Streams::new(0);
    for id in (1..32).step_by(2) {
        let k = s.open(id, true);
        assert!(s.queue(k, 65536));
    }
    let k = s.open(33, true);
    assert!(!s.queue(k, 1));
    for n in [16384, 16384, 16384, 16383] {
        assert!(s.commit(s.key(1), n, false));
    }
    assert_eq!(s.tick(30000), Err(Error::EnhanceYourCalm));
}

proptest! {
    #[test]
    fn history(ops in prop::collection::vec((0u8..9,0usize..10,1u8..100),1..128)) {
        // Independent dense table, no removal or slot reuse. Direction bits
        // denote permission, counters are total bytes delivered and consumed.
        let mut model = [(false,false,0u32,0u32);10];
        let mut next = 0;
        let mut s = Streams::new(12);
        let mut sent = 0;
        let mut now = 0;
        for (op,i,n) in ops {
            now += 20;
            s.tick(now).unwrap();
            let id = i as u32 * 2 + 1;
            let key = s.key(id);
            let (local,remote,total,done) = &mut model[i];
            let live = *local || *remote;
            match op {
                0 if !live => {
                    let opened = matches!(s.feed(id,4,Payload::Headers(&[])).unwrap(),Action::Open(..));
                    prop_assert_eq!(opened,i>=next);
                    if opened { next=i+1; *local=true; *remote=true; }
                }
                1|2 if *remote => {
                    let b = vec![0;n as usize];
                    s.feed(id,op-1,Payload::Data(&b)).unwrap();
                    *total += n as u32;
                    *remote=op==1;
                }
                3 => { prop_assert_eq!(s.commit(key,0,true),*local); *local=false; }
                4 if live => {
                    let offset = (n as u32).min(*total);
                    prop_assert_eq!(s.consume(key,offset),offset.saturating_sub(*done));
                    *done=(*done).max(offset);
                }
                5|6 if i<next => {
                    if op==5 { s.cancel(key).unwrap(); } else { s.feed(id,0,Payload::Reset(0)).unwrap(); }
                    *local=false; *remote=false;
                }
                7 => { s.grant(None); s.grant(Some(key)); }
                8 => {
                    prop_assert_eq!(s.queue(key,n.into()),*local);
                    if *local { assert!(s.commit(key,n.into(),false)); sent+=n as i64; }
                }
                _ => ()
            }
            let held:u32 = model.iter().filter(|m|m.0||m.1).map(|m|m.2-m.3).sum();
            prop_assert_eq!(s.receive.held,held);
            prop_assert_eq!(s.receive.pending+s.receive.free+held,MIB);
            prop_assert_eq!(s.send,INITIAL as i64-sent);
            for (j,m) in model.iter().enumerate() {
                let found=s.find(s.key(2*j as u32+1));
                prop_assert_eq!(found.is_some(),m.0||m.1);
                if let Some(idx)=found {
                    let entry=&s.live[idx];
                    prop_assert_eq!((entry.ends.local,entry.ends.remote),(!m.0,!m.1));
                    prop_assert_eq!(entry.receive.free+entry.receive.pending+m.2-m.3,INITIAL);
                }
            }
        }
    }
}
