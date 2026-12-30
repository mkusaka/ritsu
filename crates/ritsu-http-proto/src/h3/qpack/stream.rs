use super::Error;
#[cfg(verus_only)]
use vstd::prelude::*;

/// State of one incoming QPACK instruction stream, after its stream type.
/// The first error sticks. Closing either stream is an HTTP/3 critical stream error.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instructions(State);

#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Encoder,
    Decoder,
    More(u64, u8),
    Failed(Error),
}

#[cfg(verus_only)]
verus! {
spec fn next(s: State, b: u8) -> State {
    match s {
        State::Encoder => if b == 32 { s } else { State::Failed(Error::EncoderStream) },
        State::Decoder => if 64 <= b < 127 { s } else if b == 127 { State::More(63, 0) }
            else { State::Failed(Error::DecoderStream) },
        State::More(n, shift) => {
            let sum = n as int + (((b % 128) as u64) << shift) as int;
            if shift > 56 || sum >= 0x4000_0000_0000_0000 || (shift == 56 && b >= 128) {
                State::Failed(Error::DecoderStream)
            } else if b < 128 { State::Decoder } else { State::More(sum as u64, (shift + 7) as u8) }
        },
        State::Failed(_) => s,
    }
}

pub closed spec fn transition(s: Instructions, b: u8) -> Instructions {
    Instructions(next(s.0, b))
}
pub open spec fn advance(s: Instructions, data: Seq<u8>) -> Instructions
    decreases data.len(),
{
    if data.len() == 0 { s } else { transition(advance(s, data.drop_last()), data.last()) }
}
}

// Both Delta Base and a cancellation ID can be 62 bits even on a 32-bit host.
#[cfg_attr(verus_only, verus_spec(r => ensures r == next(s, b)))]
fn step(s: State, b: u8) -> State {
    match s {
        State::Encoder if b != 0x20 => State::Failed(Error::EncoderStream),
        State::Decoder if b == 0x7f => State::More(63, 0),
        State::Decoder if !(0x40..0x80).contains(&b) => State::Failed(Error::DecoderStream),
        State::More(n, shift) => {
            if shift > 56 || (shift == 56 && b >= 128) {
                return State::Failed(Error::DecoderStream);
            }
            let digit = ((b % 128) as u64) << shift;
            let Some(sum) = n.checked_add(digit) else {
                return State::Failed(Error::DecoderStream);
            };
            if sum >= 0x4000_0000_0000_0000 {
                State::Failed(Error::DecoderStream)
            } else if b < 128 {
                State::Decoder
            } else {
                State::More(sum, shift + 7)
            }
        }
        _ => s,
    }
}

// Required Insert Count must be zero, so a negative sign always underflows.
#[cfg_attr(verus_only, verus_spec(r => ensures
    r.is_ok() ==> w.len() >= 2 && w[0] == 0 && w[1] < 128 && 2 <= w.len() - r.unwrap().len() <= 11
        && r.unwrap()@ == w@.skip(w.len()-r.unwrap().len()),
    w.len() >= 2 && w[0] == 0 && w[1] < 127 ==> r.is_ok() && r.unwrap()@ == w@.skip(2),
))]
pub(super) fn section(w: &[u8]) -> Result<&[u8], Error> {
    if w.len() < 2 || w[0] != 0 || w[1] >= 128 {
        return Err(Error::DecompressionFailed);
    }
    if w[1] < 127 {
        return Ok(&w[2..]);
    }
    let mut state = State::More(127, 0);
    let mut i = 2;
    #[cfg_attr(verus_only, verus_spec(
        invariant 2 <= i <= w.len(), i <= 11, w[0] == 0, w[1] == 127,
        decreases 11 - i,
    ))]
    while i < w.len()
        // Two prefix bytes and at most nine continuation digits.
        && i < 11
    {
        state = step(state, w[i]);
        i += 1;
        match state {
            State::Decoder => return Ok(&w[i..]),
            State::More(..) => (),
            _ => return Err(Error::DecompressionFailed),
        }
    }
    Err(Error::DecompressionFailed)
}

#[cfg_attr(verus_only, verus_verify)]
impl Instructions {
    /// Only Set Dynamic Table Capacity 0 is legal.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == start(true)))]
    pub fn encoder() -> Self {
        Self(State::Encoder)
    }

    /// Only Stream Cancellation is legal (RFC 9204 §2.2.2).
    #[cfg_attr(verus_only, verus_spec(r => ensures r == start(false)))]
    pub fn decoder() -> Self {
        Self(State::Decoder)
    }

    /// Consume a fragment, retaining an unfinished cancellation across calls.
    #[cfg_attr(verus_only, verus_spec(r => ensures
        *final(self) == advance(*old(self), data@),
        r == result(*final(self)),
    ))]
    pub fn feed(&mut self, data: &[u8]) -> Result<(), Error> {
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant i <= data.len(), *self == advance(*old(self), data@.take(i as int)),
            decreases data.len() - i,
        ))]
        while i < data.len() {
            #[cfg(verus_only)]
            proof! {
                assert(data@.take(i + 1).drop_last() =~= data@.take(i as int));
                reveal_with_fuel(advance, 2);
            }
            self.0 = step(self.0, data[i]);
            i += 1;
        }
        #[cfg(verus_only)]
        proof! { assert(data@.take(i as int) =~= data@); }
        match self.0 {
            State::Failed(e) => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(verus_only)]
verus! {
pub closed spec fn start(encoder: bool) -> Instructions {
    Instructions(if encoder { State::Encoder } else { State::Decoder })
}
pub closed spec fn result(s: Instructions) -> Result<(), Error> {
    match s.0 { State::Failed(e) => Err(e), _ => Ok(()) }
}
}
