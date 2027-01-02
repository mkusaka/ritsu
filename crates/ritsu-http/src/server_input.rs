//! Consume only the wire prefix certified by the HTTP/1 decoder.
use super::{
    proto::{BodyDecoder, BodyEvent, ParseError},
    server_steps::{drain, Next},
};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(out =>
    requires old(body).wf(), *old(start) <= input.len(), old(dst).len() > 0,
    ensures final(body).wf(), *old(start) <= *final(start) <= input.len(),
        final(dst).len() == old(dst).len(),
        match out {
            Err(_) => *final(start) == *old(start),
            Ok(piece) => {
                let bytes = input@.subrange(*old(start) as int, *final(start) as int);
                &&& old(body).consumed(*final(body), bytes, match piece { Some(n) => n as int, None => 0int })
                &&& match piece {
                    None => *final(start) == input.len() && !final(body).done(),
                    Some(n) => n <= final(dst).len() && n <= bytes.len() &&
                        (n == 0 ==> final(body).done()) &&
                        final(dst)@.take(n as int) == bytes.skip(bytes.len()-n),
                }
            },
        },
))]
pub(crate) fn take(
    body: &mut BodyDecoder,
    input: &[u8],
    start: &mut usize,
    dst: &mut [u8],
) -> Result<Option<usize>, ParseError> {
    let (used, event) = body.decode(&input[*start..], dst.len())?;
    #[cfg(verus_only)]
    proof! {
        assert(input@.skip(*start as int).take(used as int) =~=
            input@.subrange(*start as int, *start + used));
    }
    let result = match event {
        BodyEvent::Data(data) => {
            dst[..data.len()].copy_from_slice(data);
            #[cfg(verus_only)]
            proof! {
                assert(dst@.take(data.len() as int) =~= data@);
                assert(input@.subrange(*start as int, *start+used).skip(used-data.len()) =~= data@);
            }
            Some(data.len())
        }
        BodyEvent::End => Some(0),
        BodyEvent::NeedInput => None,
    };
    *start += used;
    Ok(result)
}

/// Limit the offer to payload before the next wire boundary.
#[cfg_attr(verus_only, verus_spec(n => ensures
    n <= room, n <= budget, n <= 65536, n <= body.payload_left(),
    n > 0 ==> n > 16384,
))]
pub(super) fn direct_window(body: &BodyDecoder, room: usize, budget: u64) -> usize {
    let left = body.contiguous_payload();
    let n = room.min(left.min(budget).min(64 * 1024) as usize);
    if n > 16 * 1024 {
        n
    } else {
        0
    }
}

/// Record the payload slice through the same decoder as buffered input.
#[cfg_attr(verus_only, verus_spec(r =>
    requires old(body).wf(), 0 < bytes.len() <= old(body).payload_left(),
    ensures r == Ok(bytes.len()), final(body).wf(),
        old(body).consumed(*final(body), bytes@, bytes.len() as int),
))]
pub(super) fn commit_direct(body: &mut BodyDecoder, bytes: &[u8]) -> Result<usize, ParseError> {
    let (n, _event) = body.decode(bytes, bytes.len())?;
    #[cfg(verus_only)]
    proof! {
        assert(bytes@.take(n as int) =~= bytes@);
        assert(match _event { BodyEvent::Data(data) => data.len() == bytes.len(), _ => false });
    }
    Ok(n)
}

/// None requests a refill; Some says whether another head may follow.
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(body).wf(), *old(start) <= input.len(),
    ensures final(body).wf(), *old(start) <= *final(start) <= input.len(), *final(left) <= *old(left),
        old(body).left() == Some(0) ==> out == Ok(Some(true)) && *final(start) == *old(start)
            && *final(left) == *old(left) && *final(body) == *old(body),
        out == Ok(None) ==> *final(start) == input.len(),
        out == Ok(Some(true)) ==> final(body).done(),
        out == Ok(None) || out == Ok(Some(true)) ==> old(body).consumed(*final(body),
            input@.subrange(*old(start) as int, *final(start) as int), *old(left) - *final(left)),
))]
pub(super) fn drain_buffer(
    body: &mut BodyDecoder,
    input: &[u8],
    start: &mut usize,
    left: &mut u64,
) -> Result<Option<bool>, ParseError> {
    #[cfg(verus_only)]
    proof! {
        body.empty_prefix();
        assert(input@.subrange(*start as int, *start as int) =~= Seq::<u8>::empty());
    }
    #[cfg_attr(verus_only, verus_spec(invariant
        body.wf(), *old(start) <= *start <= input.len(), *left <= *old(left),
        old(body).left() == Some(0) ==> *body == *old(body) && *start == *old(start) && *left == *old(left),
        old(body).consumed(*body, input@.subrange(*old(start) as int, *start as int), *old(left) - *left),
        decreases input.len() - *start,
    ))]
    loop {
        #[cfg(verus_only)]
        proof_decl! { let ghost before = (*body, *start, *left); }
        let (used, event) = body.decode(&input[*start..], usize::MAX)?;
        let size = match event {
            BodyEvent::End => None,
            BodyEvent::Data(data) => Some(data.len() as u64),
            BodyEvent::NeedInput => Some(0),
        };
        *start += used;
        #[cfg(verus_only)]
        proof! {
            let (prior, pos, budget) = before;
            let a = input@.subrange(*old(start) as int, pos as int);
            let b = input@.skip(pos as int).take(used as int);
            let n = match size { Some(k) => k as int, None => 0int };
            old(body).join_prefix(prior, *body, a, b, *old(left)-budget, n);
            assert(a+b =~= input@.subrange(*old(start) as int, *start as int));
        }
        match drain(*left, size) {
            Next::Drain(rest) => *left = rest,
            Next::Reuse => return Ok(Some(true)),
            Next::Close | Next::Stop => return Ok(Some(false)),
        }
        if matches!(event, BodyEvent::NeedInput) {
            return Ok(None);
        }
    }
}
