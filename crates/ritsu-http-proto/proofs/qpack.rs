#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h3/qpack/types.rs"]
mod types;
use types::Error;
#[path = "../src/h3/qpack/stream.rs"]
mod stream;
use stream::*;
#[path = "hpack.rs"]
mod hpack;
use hpack::bounds;
#[path = "../src/h3/qpack/number.rs"]
mod number;
#[path = "../src/h3/qpack/line.rs"]
mod line;
#[path = "specs/qpack.rs"]
mod spec;
#[path = "../src/h3/qpack/encode.rs"]
mod encode;
#[path = "../src/h3/qpack/decode.rs"]
mod decode;
fn main() {}

verus! {
fn round_trip<F: Fn(&[u8], &mut [u8]) -> Result<usize, Error>>(
    t: &[line::Entry], limit: usize, fields: &[bounds::Field], expand: &F,
)
    requires t.len() == 99, limit <= 65536,
        forall|d: &[u8], buf: &mut [u8]| buf.len() <= 8192 ==> #[trigger] expand.requires((d,buf)),
{
    let result = encode::encode(t, limit, fields);
    assert(spec::bounded(fields@,limit) ==> result.is_ok());
    if let Ok(wire) = result {
        let decoded = decode::decode(t, limit, &wire, expand);
        assert(decoded.is_ok() && spec::same(decoded.unwrap()@, fields@));
    }
}

proof fn concat(s: Instructions, a: Seq<u8>, b: Seq<u8>)
    ensures advance(s, a + b) == advance(advance(s, a), b),
    decreases b.len(),
{
    if b.len() > 0 {
        concat(s, a, b.drop_last());
        assert((a+b).drop_last() =~= a+b.drop_last());
        assert((a+b).last() == b.last());
    } else {
        assert(a+b =~= a);
    }
}

fn split(s: Instructions, bytes: &[u8], cut: usize)
    requires cut <= bytes.len(),
{
    let mut whole = s;
    let mut pieces = s;
    let once = whole.feed(bytes);
    let a = &bytes[..cut];
    let b = &bytes[cut..];
    let _ = pieces.feed(a);
    let twice = pieces.feed(b);
    proof { concat(s, a@, b@); }
    assert(a@ + b@ =~= bytes@);
    assert(whole == pieces && once == twice);
}
}
