//! Standalone proof experiment. See docs/research-verification.md.
#![cfg_attr(verus_only, feature(proc_macro_hygiene))]
#[cfg(verus_only)]
use vstd::prelude::*;

#[allow(dead_code)]
#[path = "../../crates/ritsu-http-proto/src/h2/frame.rs"]
mod frame;
#[allow(dead_code)]
#[path = "../../crates/ritsu-http-proto/src/h2/frame_bytes.rs"]
mod frame_bytes;
#[allow(dead_code)]
#[path = "../../crates/ritsu-http-proto/src/h2/settings.rs"]
mod settings;

// Length, type and raw flags. Canonical connection headers only (stream word zero).
type Header = (usize, u8, u8);

#[cfg(verus_only)]
verus! {
    spec fn fields(b: Seq<u8>) -> Header {
        ((b[0] * 65536 + b[1] * 256 + b[2]) as usize, b[3], b[4])
    }
    spec fn connection(b: Seq<u8>) -> bool {
        b[5] == 0 && b[6] == 0 && b[7] == 0 && b[8] == 0
    }
    spec fn legal(h: Header) -> bool {
        (h.1 == 6 && h.0 == 8) || (h.1 == 7 && 8 <= h.0 <= 16384)
    }
    proof fn unique(a: Seq<u8>, b: Seq<u8>)
        requires a.len() == 9, b.len() == 9, connection(a), connection(b), fields(a) == fields(b),
        ensures a == b,
    {
        assert(a[0] == b[0] && a[1] == b[1] && a[2] == b[2]);
        assert(a =~= b);
    }
}

#[cfg_attr(verus_only, verus_spec(b =>
    requires h.0 <= 16384,
    ensures fields(b@) == h, connection(b@),
))]
fn encode(h: Header) -> [u8; 9] {
    [
        0,
        (h.0 / 256) as u8,
        (h.0 % 256) as u8,
        h.1,
        h.2,
        0,
        0,
        0,
        0,
    ]
}

#[cfg(verus_only)]
verus! {
    // The byte and split arguments need only the decoder's contract.
    fn laws(h: Header, input: &[u8], cut: usize, parse: impl Fn(&[u8]) -> Option<Header>,
        Ghost(accept): Ghost<spec_fn(Header) -> bool>)
        requires cut <= input.len(), accept(h),
            forall|v: Header| #[trigger] accept(v) ==> v.0 <= 16384,
            forall|b: &[u8]| b.len() == 9 ==> #[trigger] parse.requires((b,)),
            forall|b: &[u8], r| b.len() == 9 && #[trigger] parse.ensures((b,), r) ==>
                r == if connection(b@) && accept(fields(b@)) { Some(fields(b@)) } else { None },
    {
        let encoded = encode(h);
        let decoded = parse(&encoded);
        assert(decoded == Some(h));
        let mut one = Vec::new();
        let mut two = Vec::new();
        let (n, tail) = frame_bytes::gather(&mut one, input, 9);
        let (a, left) = frame_bytes::gather(&mut two, &input[..cut], 9);
        let (b, right) = frame_bytes::gather(&mut two, &input[cut..], 9);
        assert(n == a + b && n <= 9);
        assert(tail@ =~= left@ + right@);
        assert(one@ =~= two@);
        if n == 9 {
            let x = parse(&one);
            let y = parse(&two);
            assert(x == y && (x.is_some() ==> x.unwrap().0 <= 16384));
            if let Some(value) = x {
                let back = encode(value);
                proof { unique(back@, one@); }
                assert(back@ == input@.take(9));
            }
        }
    }
}

mod direct {
    use super::*;

    #[cfg_attr(verus_only, verus_spec(r =>
        requires b.len() == 9,
        ensures r == if connection(b@) && legal(fields(b@)) { Some(fields(b@)) } else { None },
    ))]
    pub(super) fn parse(b: &[u8]) -> Option<Header> {
        let n = frame_bytes::size(b, 16384)?;
        if b[5] != 0 || b[6] != 0 || b[7] != 0 || b[8] != 0 {
            return None;
        }
        match b[3] {
            6 if n == 8 => Some((n, 6, b[4])),
            7 if n >= 8 => Some((n, 7, b[4])),
            _ => None,
        }
    }

    #[cfg(verus_only)]
    verus! {
        fn check(h: Header, input: &[u8], cut: usize)
            requires legal(h), cut <= input.len(),
        {
            laws(h, input, cut, parse, Ghost(|x| legal(x)));
        }
    }
}

mod choice {
    use super::*;

    type Rule = (u8, usize, usize);
    type Pair = (Rule, Rule);
    #[cfg_attr(verus_only, verus_verify)]
    pub(super) const RULES: Pair = ((6, 8, 8), (7, 8, 16384));

    #[cfg(verus_only)]
    verus! {
        pub(super) open spec fn accepts(p: Pair, h: Header) -> bool {
            h.0 <= 16384 && (fits(p.0, h) || fits(p.1, h))
        }
        proof fn instance(h: Header) ensures accepts(RULES, h) == legal(h) {}
    }

    #[cfg_attr(verus_only, verus_verify(dual_spec(fits), open))]
    #[cfg_attr(verus_only, verus_spec(ok => ensures ok == fits(r, h), opens_invariants none no_unwind))]
    pub(super) fn tagged(r: Rule, h: Header) -> bool {
        h.1 == r.0 && r.1 <= h.0 && h.0 <= r.2
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires b.len() == 9,
        ensures r == if connection(b@) && accepts(p, fields(b@)) { Some(fields(b@)) } else { None },
    ))]
    pub(super) fn parse(p: Pair, b: &[u8]) -> Option<Header> {
        let n = frame_bytes::size(b, 16384)?;
        let h = (n, b[3], b[4]);
        if b[5] != 0 || b[6] != 0 || b[7] != 0 || b[8] != 0 {
            return None;
        }
        if tagged(p.0, h) || tagged(p.1, h) {
            Some(h)
        } else {
            None
        }
    }

    #[cfg(verus_only)]
    verus! {
        fn check(p: Pair, h: Header, input: &[u8], cut: usize)
            requires accepts(p, h), cut <= input.len(),
        {
            let parser = |b: &[u8]| -> (r: Option<Header>)
                requires b.len() == 9,
                ensures r == if connection(b@) && accepts(p, fields(b@)) { Some(fields(b@)) } else { None },
                { parse(p, b) };
            laws(h, input, cut, parser, Ghost(|x| accepts(p, x)));
        }
    }
}

#[cfg(test)]
mod sample {
    use super::*;
    use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
    use std::{alloc::System, hint::black_box};

    #[global_allocator]
    static ALLOC: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

    #[test]
    fn compare() {
        for (name, parse) in [
            ("direct", direct::parse as fn(&[u8]) -> Option<Header>),
            ("choice", |b: &[u8]| choice::parse(choice::RULES, b)),
        ] {
            let region = Region::new(ALLOC);
            let mut buf = Vec::with_capacity(9);
            let mut cases = 0;
            for n in [0, 7, 8, 9, 16384, 16385, 16777215] {
                for tag in 0..=255 {
                    for stream in [0, 1] {
                        let mut wire = [0, 0, 0, tag, 255, 0, 0, 0, stream, 42];
                        wire[..3].copy_from_slice(&(n as u32).to_be_bytes()[1..]);
                        let ok = stream == 0
                            && ((tag == 6 && n == 8) || (tag == 7 && (8..=16384).contains(&n)));
                        for cut in 0..=wire.len() {
                            buf.clear();
                            let (a, _) = frame_bytes::gather(&mut buf, &wire[..cut], 9);
                            let (b, _) = frame_bytes::gather(&mut buf, &wire[cut..], 9);
                            assert_eq!(a + b, 9);
                            let h = black_box(parse(black_box(&buf)));
                            assert_eq!(h, ok.then_some((n, tag, 255)));
                            if let Some(h) = h {
                                assert_eq!(encode(h), wire[..9]);
                            }
                            cases += 1;
                        }
                    }
                }
            }
            let stats = region.change();
            eprintln!(
                "{name}: {cases} cases, {} allocations, {} reallocations",
                stats.allocations, stats.reallocations
            );
            assert_eq!((stats.allocations, stats.reallocations), (1, 0));
        }
    }
}
