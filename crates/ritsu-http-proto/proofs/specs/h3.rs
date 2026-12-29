use super::*;
use h3::streams::{Stage, Uni};

verus! {
// Abstract state of one ordered input. Failures are absorbing; a delivered
// request has no further transitions that can grant delivery.
pub enum State {
    Request(Stage, Option<u64>, u64),
    Control(bool, bool, bool, bool, Option<u64>, Option<u64>),
    Failed(Error),
}

pub open spec fn extension(t: u64) -> bool {
    !(t == 0 || t == 1 || t == 2 || t == 3 || t == 4 || t == 5 || t == 6 || t == 7 || t == 8 || t == 9 || t == 13)
}

pub open spec fn advance(q: State, t: u64, n: int, p: Option<u64>, length: Option<u64>) -> State {
    match q {
        State::Failed(_) => q,
        State::Request(stage,expected,total) => {
            if stage == Stage::Delivered { State::Failed(Error::Unexpected) }
            else if extension(t) { q }
            else if t == 1 && stage == Stage::Initial { State::Request(Stage::Body,length,0) }
            else if t == 1 && stage == Stage::Body {
                if length.is_some() || (expected.is_some() && expected.unwrap() != total) { State::Failed(Error::Message) }
                else { State::Request(Stage::Trailers,expected,total) }
            } else if t == 0 && stage == Stage::Body {
                if expected.is_some() && total + n > expected.unwrap() { State::Failed(Error::Message) }
                else if total + n > 1048576 { State::Failed(Error::ExcessiveLoad) }
                else { State::Request(Stage::Body,expected,(total + n) as u64) }
            } else { State::Failed(Error::Unexpected) }
        },
        State::Control(c,e,d,settings,g,m) => {
            if !c { State::Failed(Error::StreamCreation) }
            else if !settings {
                if t == 4 { State::Control(c,e,d,true,g,m) } else { State::Failed(Error::MissingSettings) }
            } else if extension(t) { q }
            else if t == 7 && p.is_some() && (g.is_none() || p.unwrap() <= g.unwrap()) {
                State::Control(c,e,d,true,p,m)
            } else if t == 13 && p.is_some() && (m.is_none() || m.unwrap() <= p.unwrap()) {
                State::Control(c,e,d,true,g,p)
            } else if t == 7 || t == 13 || t == 3 { State::Failed(Error::Id) }
            else { State::Failed(Error::Unexpected) }
        },
    }
}

pub open spec fn read(q: State, s: Seq<u8>, length: Option<u64>) -> (State,Packet) {
    if let State::Failed(e) = q { (q,Err(e)) }
    else { match packet(s) {
        Err(e) => (State::Failed(e),Err(e)),
        Ok(None) => (q,Ok(None)),
        Ok(Some((t,b,p,left))) => {
            let next = advance(q,t,b.len() as int,p,length);
            if let State::Failed(e) = next { (next,Err(e)) } else { (next,packet(s)) }
        },
    } }
}

pub open spec fn finish(q: State, partial: bool) -> (State, Result<bool,Error>) {
    match q {
        State::Failed(e) => (q,Err(e)),
        State::Request(stage,expected,total) => {
            if stage == Stage::Delivered { (q,Ok(false)) }
            else if partial { (State::Failed(Error::Frame),Err(Error::Frame)) }
            else if stage == Stage::Initial { (State::Failed(Error::Incomplete),Err(Error::Incomplete)) }
            else if expected.is_some() && expected.unwrap() != total { (State::Failed(Error::Message),Err(Error::Message)) }
            else { (State::Request(Stage::Delivered,expected,total),Ok(true)) }
        },
        _ => (q,Err(Error::Unexpected)),
    }
}

pub type Opening = Result<Option<(Uni,Seq<u8>)>,Error>;
pub open spec fn opening(r: Result<Option<(Uni,&[u8])>,Error>) -> Opening {
    match r { Err(e) => Err(e), Ok(None) => Ok(None), Ok(Some((u,b))) => Ok(Some((u,b@))) }
}
pub open spec fn register(q: State, s: Seq<u8>) -> (State,Opening) {
    match q {
        State::Failed(err) => (q,Err(err)),
        State::Control(c,e,d,settings,g,m) => {
            let t = value(s);
            if !ready(s) { (q,Ok(None)) }
            else if t == 1 || (t == 0 && c) || (t == 2 && e) || (t == 3 && d) {
                (State::Failed(Error::StreamCreation),Err(Error::StreamCreation))
            } else {
                let u = if t == 0 { Uni::Control } else if t == 2 { Uni::Encoder }
                    else if t == 3 { Uni::Decoder } else { Uni::Ignore };
                (State::Control(c || t == 0,e || t == 2,d || t == 3,settings,g,m),Ok(Some((u,tail(s)))))
            }
        },
        _ => (q,Err(Error::Unexpected)),
    }
}
}
