#![no_main]
use libfuzzer_sys::fuzz_target;
use ritsu_http_proto::h2::{
    frame::{Codec, PREFACE},
    streams::{Action, Error, Key, Streams},
};

const MIB: u32 = 1 << 20;
const SETTINGS: &[u8] = &[0, 0, 0, 4, 0, 0, 0, 0, 0];

struct Live {
    key: Key,
    received: u32,
    held: u32,
    queued: u32,
}

fn record(action: Action<'_>, live: &mut Vec<Live>, controls: &mut usize, trace: &mut Vec<String>) {
    trace.push(format!("{action:?}"));
    match action {
        Action::Open(key, _) | Action::NotImplemented(key) => {
            assert!(!live.iter().any(|s| s.key == key));
            live.push(Live {
                key,
                received: 0,
                held: 0,
                queued: 0,
            });
            assert!(live.len() <= 100);
        }
        Action::Data(key, bytes, _) => {
            let s = live.iter_mut().find(|s| s.key == key).unwrap();
            s.received += bytes.len() as u32;
            s.held += bytes.len() as u32;
            assert!(s.held <= 65_535);
            assert!(live.iter().map(|s| s.held).sum::<u32>() <= MIB);
        }
        Action::Cancelled(key, _) => live.retain(|s| s.key != key),
        Action::Reset(id, _) => {
            live.retain(|s| s.key.id() != id);
            *controls += 1;
        }
        Action::Ack | Action::Pong(_) => *controls += 1,
        _ => {}
    }
    assert!(*controls <= 128);
}

fn run(mut wire: &[u8], ops: &[u8], step: usize, trace: &mut Vec<String>) -> Result<(), Error> {
    let mut codec = Codec::new();
    assert!(codec.advance(codec.pending().len()));
    let mut streams = Streams::new(1);
    streams.settings_written();
    let mut live = Vec::new();
    let mut controls = 0;
    let mut now = 0;
    let mut ops = ops.iter().copied();
    // Schedule commands at frame boundaries, never at transport read boundaries.
    while !wire.is_empty() || ops.len() != 0 {
        let op = ops.next().unwrap_or(0);
        let i = usize::from(op / 10) % live.len().max(1);
        match op % 10 {
            0 if !wire.is_empty() => loop {
                let n = wire.len().min(step);
                let (used, event) = codec.receive(&wire[..n]);
                assert!((1..=n).contains(&used));
                wire = &wire[used..];
                match event {
                    Err(e) => {
                        assert_eq!(codec.receive(SETTINGS), (0, Err(e)));
                        trace.push(format!("fatal {e:?} {}", wire.len()));
                        return Ok(());
                    }
                    Ok(None) if !wire.is_empty() => continue,
                    Ok(None) => break,
                    Ok(Some(frame)) => {
                        trace.push(format!("{frame:?} {}", wire.len()));
                        let (action, fields) = streams.receive(frame, op < 128)?;
                        assert_eq!(
                            fields.is_some(),
                            matches!(action, Action::Open(..) | Action::Trailers(_))
                        );
                        record(action, &mut live, &mut controls, trace);
                        break;
                    }
                }
            },
            3 => {
                let n = streams.grant(None);
                assert!(n <= MIB);
                trace.push(format!("grant {n}"));
            }
            7 => trace.push(format!("stop {}", streams.stop())),
            8 if controls != 0 => {
                streams.control_sent();
                controls -= 1;
            }
            9 => {
                now += 10_000 / (1 + u64::from(op / 10));
                loop {
                    let action = streams.tick(now)?;
                    if action == Action::None {
                        break;
                    }
                    record(action, &mut live, &mut controls, trace);
                }
            }
            kind if !live.is_empty() => {
                let s = &mut live[i];
                match kind {
                    1 => {
                        let n = streams.consume(s.key, s.received);
                        assert_eq!(n, s.held);
                        s.held = 0;
                    }
                    2 => {
                        let n = streams.grant(Some(s.key));
                        assert!(n <= 65_535);
                        trace.push(format!("stream grant {n}"));
                    }
                    4 => {
                        let accepted = streams.queue(s.key, 65_536);
                        trace.push(format!("queue {accepted}"));
                        if accepted {
                            assert_eq!(s.queued, 0);
                            s.queued = 65_536;
                            assert!(live.iter().map(|s| s.queued).sum::<u32>() <= MIB);
                        }
                    }
                    5 => {
                        let n = streams.writable(s.key);
                        assert!(n <= 16_384 && n <= s.queued);
                        trace.push(format!("write {n}"));
                        if n != 0 {
                            assert!(streams.commit(s.key, n, false));
                            s.queued -= n;
                            streams.written(n, false);
                        }
                    }
                    6 => {
                        let action = streams.cancel(s.key)?;
                        record(action, &mut live, &mut controls, trace);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    trace.push(format!("eof {:?}", codec.finish()));
    Ok(())
}

fuzz_target!(|data: &[u8]| {
    let Some((&count, rest)) = data.split_first() else {
        return;
    };
    if data.len() > 4096 {
        return;
    }
    let (ops, bytes) = rest.split_at(usize::from(count).min(rest.len()));
    let wire = [PREFACE, SETTINGS, bytes].concat();
    let mut whole = Vec::new();
    let mut split = Vec::new();
    let expected = run(&wire, ops, wire.len(), &mut whole);
    let step = 1 + usize::from(ops.first().copied().unwrap_or(0));
    assert_eq!(run(&wire, ops, step, &mut split), expected);
    assert_eq!(split, whole);
});
