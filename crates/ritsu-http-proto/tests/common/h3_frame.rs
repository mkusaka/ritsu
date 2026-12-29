use ritsu_http_proto::h3::streams::{Peer, Request, Uni};
use ritsu_http_proto::h3::{frame, Error};

#[derive(Debug, PartialEq, Eq)]
struct Trace<'a> {
    events: Vec<(u64, &'a [u8], Option<u64>)>,
    rest: &'a [u8],
    end: Result<bool, Error>,
}

fn trace(bytes: &[u8], control: bool, length: Option<u64>, step: usize) -> Trace<'_> {
    let mut peer = Peer::start();
    peer.open(&[0]).unwrap();
    let mut request = Request::start();
    let mut events = Vec::new();
    let mut at = 0;
    let mut end = step.min(bytes.len());
    let result = loop {
        let input = &bytes[at..end];
        let event = if control {
            peer.control(input)
        } else {
            request.receive(input, length)
        };
        match event {
            Ok(Some((f, tail))) => {
                assert!(tail.len() < input.len());
                at = end - tail.len();
                assert_eq!(tail, &bytes[at..end]);
                let mut wire = frame::encode(f.kind, f.payload).unwrap();
                wire.extend_from_slice(&[33, 0]);
                let (again, rest) = frame::decode(&wire).unwrap().unwrap();
                assert!(again == f);
                assert_eq!(rest, &[33, 0]);
                events.push((f.kind, f.payload, f.parameter));
            }
            Ok(None) if end < bytes.len() => end = (end + step).min(bytes.len()),
            Ok(None) if control => break peer.close(Uni::Control).map(|()| false),
            Ok(None) => {
                let result = request.finish(input);
                assert_ne!(request.finish(input), Ok(true));
                break result;
            }
            Err(e) => {
                if control {
                    assert_eq!(peer.control(&[]).err(), Some(e));
                } else {
                    assert_eq!(request.finish(&[]), Err(e));
                }
                break Err(e);
            }
        }
    };
    Trace {
        events,
        rest: &bytes[at..],
        end: result,
    }
}

#[cfg(test)]
proptest::proptest! {
    #[test]
    fn generated_h3_traces(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..512)) {
        exercise(&bytes);
    }
}

pub fn exercise(data: &[u8]) {
    if data.len() > 4096 {
        return;
    }
    let mut peer = Peer::start();
    let whole = Peer::start().open(data);
    for cut in 0..=8.min(data.len()) {
        match peer.open(&data[..cut]) {
            Ok(Some((role, tail))) => {
                assert_eq!(whole, Ok(Some((role, &data[cut - tail.len()..]))));
                break;
            }
            Err(e) => {
                assert_eq!(whole, Err(e));
                break;
            }
            Ok(None) => assert!(cut < data.len() || whole == Ok(None)),
        }
    }
    let len = data.first().map(|&n| n as u64);
    let body = frame::encode(0, data).unwrap();
    let request = [&[1, 2, 0, 0][..], &body, &[1, 2, 0, 0]].concat();
    let control = [&[4, 0][..], data, &[7, 1, 0]].concat();
    for (bytes, is_control, length) in [
        (data, false, len),
        (data, true, None),
        (&request, false, None),
        (&control, true, None),
    ] {
        let whole = trace(bytes, is_control, length, bytes.len().max(1));
        assert_eq!(trace(bytes, is_control, length, 1), whole);
        let stride = 1 + data.last().copied().unwrap_or(0) as usize;
        assert_eq!(trace(bytes, is_control, length, stride), whole);
    }
}
