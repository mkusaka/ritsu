#![no_main]
use libfuzzer_sys::fuzz_target;
use ritsu_http_proto::h2::frame::{Codec, Payload, PREFACE};

const SETTINGS: &[u8] = &[0, 0, 0, 4, 0, 0, 0, 0, 0];
const SENTINEL: &[u8] = &[0, 0, 8, 6, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];

fn compare(bytes: &[u8], step: usize) {
    let mut whole = Codec::new();
    let mut parts = Codec::new();
    assert!(whole.advance(whole.pending().len()));
    assert!(parts.advance(parts.pending().len()));
    let mut at = 0;
    while at < bytes.len() {
        let (n, expected) = whole.receive(&bytes[at..]);
        let stop = at + n;
        loop {
            let end = (at + step).min(bytes.len());
            let (used, event) = parts.receive(&bytes[at..end]);
            assert!(used > 0 && used <= end - at);
            at += used;
            if event == Ok(None) {
                assert_eq!(at, end);
                if at < bytes.len() {
                    assert!(at < stop);
                    continue;
                }
            }
            assert_eq!(at, stop);
            assert_eq!(event, expected);
            break;
        }
        if expected.is_err() {
            break;
        }
        assert_eq!(whole.peer(), parts.peer());
    }
    assert_eq!(whole.finish(), parts.finish());
}

fuzz_target!(|data: &[u8]| {
    if data.len() > 4096 {
        return;
    }
    let step = data.first().copied().unwrap_or(0) as usize + 1;
    compare(data, step);
    compare(&[PREFACE, SETTINGS, data, SENTINEL].concat(), step);
    // Provide a correct length even when the raw input never would.
    if data.len() >= 9 {
        let mut input = [PREFACE, SETTINGS, data, SENTINEL].concat();
        let start = PREFACE.len() + SETTINGS.len();
        input[start..start + 3].copy_from_slice(&((data.len() - 9) as u32).to_be_bytes()[1..]);
        compare(&input, 1);
        // Unknown extension payloads may contain entire apparent frames.
        input[start + 3] = 255;
        let mut c = Codec::new();
        assert_eq!(c.receive(&input).0, start);
        let (used, result) = c.receive(&input[start..]);
        assert_eq!(result.unwrap().unwrap().payload, Payload::Skipped(255));
        assert_eq!(&input[start + used..], SENTINEL);
    }
});
