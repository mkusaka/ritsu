#[cfg(verus_only)]
use super::contract::*;
use super::{
    check::{validate, Slots},
    Field, PackError,
};
use crate::h3::{
    frame::{self, Frame},
    streams::{Request, Stage},
    Error,
};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

// The only allocating operations. The proof is parametric in the section
// codec and the shared HTTP types; neither gets access to the stream state.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) trait Sections: Sized {
    type Output;
    #[cfg_attr(verus_only, verus_spec(r => ensures r == unpack::<Self>(trailers,bytes@), no_unwind))]
    fn decode(trailers: bool, bytes: &[u8]) -> Result<Vec<Field>, PackError>;
    #[cfg_attr(verus_only, verus_spec(r => ensures r == projected::<Self,Self::Output>(trailers,list@,slots), no_unwind))]
    fn project(trailers: bool, list: &[Field], slots: Slots<'_>) -> Option<Self::Output>;
}

/// One ordered client request stream, including its terminal failure.
#[cfg_attr(verus_only, verus_verify)]
pub struct Receiver {
    machine: Request,
}

#[cfg(verus_only)]
verus! {
    pub closed spec fn state(r: Receiver) -> crate::State { crate::h3::streams::request(r.machine) }
}

/// One frame, any validated fields, and the exact unread suffix.
pub type Read<'a, T> = Result<Option<(Frame<'a>, Option<T>, &'a [u8])>, Error>;

#[cfg_attr(verus_only, verus_verify)]
impl Receiver {
    /// Start once, never to retry a reset or delivered stream.
    #[cfg_attr(verus_only, verus_spec(r => ensures state(r) == initial(), no_unwind))]
    pub fn start() -> Self {
        Self {
            machine: Request::start(),
        }
    }

    #[allow(
        clippy::question_mark,
        reason = "Verus needs explicit returns for no_unwind"
    )]
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures (state(*final(self)),outcome(r)) == joined::<C>(state(*old(self)),input@),
        no_unwind
    ))]
    pub(crate) fn step<'a, C: Sections>(&mut self, input: &'a [u8]) -> Read<'a, C::Output> {
        let stage = match self.machine.status() {
            Ok(stage) => stage,
            Err(e) => return Err(e),
        };
        let (frame, rest) = match frame::decode(input) {
            Ok(Some(pair)) => pair,
            Ok(None) => return Ok(None),
            Err(e) => return Err(self.machine.reject(e)),
        };
        if frame.kind == 1 && matches!(stage, Stage::Initial | Stage::Body) {
            let trailers = matches!(stage, Stage::Body);
            let fields = match C::decode(trailers, frame.payload) {
                Ok(fields) => fields,
                Err(reason) => {
                    let e = if matches!(reason, PackError::Limit) {
                        Error::ExcessiveLoad
                    } else {
                        Error::DecompressionFailed
                    };
                    return Err(self.machine.reject(e));
                }
            };
            let Some(slots) = validate(fields.as_slice(), trailers) else {
                return Err(self.machine.reject(Error::Message));
            };
            if let Err(e) = self
                .machine
                .apply(1, frame.payload.len() as u64, slots.length)
            {
                return Err(e);
            }
            return match C::project(trailers, fields.as_slice(), slots) {
                Some(section) => Ok(Some((frame, Some(section), rest))),
                None => Err(self.machine.reject(Error::Message)),
            };
        }
        match self
            .machine
            .apply(frame.kind, frame.payload.len() as u64, None)
        {
            Ok(()) => Ok(Some((frame, None, rest))),
            Err(e) => Err(e),
        }
    }

    /// Call at FIN after draining complete frames. Only `Ok(true)` grants delivery.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures (state(*final(self)),r) == crate::finish(state(*old(self)),rest.len() > 0),
        no_unwind
    ))]
    pub fn finish(&mut self, rest: &[u8]) -> Result<bool, Error> {
        self.machine.finish(rest)
    }
}
