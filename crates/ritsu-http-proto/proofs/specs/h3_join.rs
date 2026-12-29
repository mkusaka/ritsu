use super::{join::{Read, Receiver, Sections, state}, check::Slots, length::lengths, policy::{scan, valid}, Field, PackError};
use crate::{advance, h3::{Error, streams::Stage}, packet, State};
use vstd::prelude::*;

verus! {
// No axiom about either answer. Vary the codec, the shared lexical checks
// and their output arbitrarily; they receive only these exact arguments.
pub(crate) uninterp spec fn unpack<C>(trailers:bool, input:Seq<u8>) -> Result<Vec<Field>,PackError>;
pub(crate) uninterp spec fn projected<C,O>(trailers:bool, fs:Seq<Field>, q:Slots) -> Option<O>;
pub open spec fn initial() -> State { State::Request(Stage::Initial,None,0) }

pub(crate) type ResultView<T> = Result<Option<(u64,Seq<u8>,Option<T>,Seq<u8>)>,Error>;
pub(crate) open spec fn outcome<T>(r:Read<T>) -> ResultView<T> {
    match r {
        Err(e) => Err(e), Ok(None) => Ok(None),
        Ok(Some((f,fields,rest))) => Ok(Some((f.kind,f.payload@,fields,rest@))),
    }
}

pub(crate) open spec fn section<C:Sections>(stage:Stage, kind:u64, bytes:Seq<u8>)
    -> Result<(Option<C::Output>,Option<u64>),Error>
{
    let trailers = stage == Stage::Body;
    if kind != 1 || !(stage == Stage::Initial || trailers) { Ok((None,None)) }
    else { match unpack::<C>(trailers,bytes) {
        Err(PackError::Limit) => Err(Error::ExcessiveLoad),
        Err(_) => Err(Error::DecompressionFailed),
        Ok(list) => match valid(list@,trailers) {
            None => Err(Error::Message),
            Some(q) => match projected::<C,C::Output>(trailers,list@,q) {
                None => Err(Error::Message),
                Some(v) => Ok((Some(v),q.length)),
            },
        },
    } }
}

pub(crate) open spec fn joined<C:Sections>(old:State, input:Seq<u8>) -> (State,ResultView<C::Output>) {
    match old {
        State::Failed(e) => (old,Err(e)),
        State::Request(stage,_,_) => match packet(input) {
            Ok(None) => (old,Ok(None)),
            Err(e) => (State::Failed(e),Err(e)),
            Ok(Some((kind,b,p,rest))) => match section::<C>(stage,kind,b) {
                Err(e) => (State::Failed(e),Err(e)),
                Ok((output,n)) => {
                    let next = advance(old,kind,b.len() as int,p,n);
                    if let State::Failed(e) = next { (next,Err(e)) }
                    else { (next,Ok(Some((kind,b,output,rest)))) }
                },
            },
        },
        _ => (old,Err(Error::Unexpected)),
    }
}

// Even with leading zeros or comma lists, a successful later field cannot
// change a previous agreement. Reading it alone yields the same number.
proof fn unanimous(s: Seq<u8>, i:int, lo:int, hi:int, prev:Option<u64>, n:u64)
    requires 0 <= lo <= hi <= i <= s.len(), lengths(s,i,lo,hi,prev) == Some(n),
    ensures prev.is_none() || prev == Some(n), lengths(s,i,lo,hi,None) == Some(n),
    decreases s.len() - i,
{
    if i < s.len() {
        if s[i] == 44 {
            unanimous(s,i+1,i+1,i+1,crate::framing::field_number(s.subrange(lo,hi)),n);
        } else if s[i] == 32 || s[i] == 9 {
            if lo == hi { unanimous(s,i+1,i+1,i+1,prev,n); }
            else { unanimous(s,i+1,lo,hi,prev,n); }
        } else { unanimous(s,i+1,lo,i+1,prev,n); }
    }
}

proof fn occurrence(fs:Seq<Field>, k:int, q:Slots)
    requires scan(fs,false) == Some(q), 0 <= k < fs.len(), fs[k].name@ == b"content-length"@,
    ensures q.length.is_some(), q.length == lengths(fs[k].value@,0,0,0,None),
    decreases fs.len(),
{
    let prev = scan(fs.drop_last(),false).unwrap();
    if k+1 < fs.len() {
        assert(fs.drop_last()[k] == fs[k]);
        occurrence(fs.drop_last(),k,prev);
    } else { assert(fs.last() == fs[k]); }
    if fs.last().name@ == b"content-length"@ {
        reveal_byteslit(b"content-length");
        assert(fs.last().name@[0] == 99);
        unanimous(fs.last().value@,0,0,0,prev.length,q.length.unwrap());
    }
}

// Apply the production join to any initial HEADERS payload and suffix.
// Every declared length in that exact section must agree with the machine.
fn accepted_head<C: Sections>(input:&[u8], bytes:&[u8], tail:&[u8], list:Vec<Field>)
    requires packet(input@) == Ok(Some((1,bytes@,None,tail@))), unpack::<C>(false,bytes@) == Ok(list),
{
    let mut rx = Receiver::start();
    match rx.step::<C>(input) {
        Ok(Some((frame,output,rest))) => {
            assert(frame.payload@ == bytes@ && rest@ == tail@ && output.is_some());
            assert(valid(list@,false).is_some());
            let ghost q = valid(list@,false).unwrap();
            assert(q.method.is_some() && q.scheme.is_some() && q.path.is_some());
            assert(state(rx) == State::Request(Stage::Body,q.length,0));
            assert forall|k:int| 0 <= k < list.len() && (#[trigger] list@[k]).name@ == b"content-length"@
                implies q.length.is_some() && q.length == lengths(list@[k].value@,0,0,0,None) by {
                occurrence(list@,k,q);
            }
        },
        Err(e) => {
            let fatal = e.connection();
            assert(!fatal && e == Error::Message && state(rx) == State::Failed(e));
        },
        Ok(None) => { assert(false); },
    }
}
}
