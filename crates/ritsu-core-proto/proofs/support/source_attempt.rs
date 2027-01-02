//! Scalar projection of the native adapters. None of the driver observations
//! certifies emptiness. Errors here stand for classifications of native errors.
#[path = "../../../ritsu/src/core/source/attempt.rs"]
pub(crate) mod attempt;

use std::{sync::Arc, task::Poll};
use vstd::prelude::*;

type Waker = ();

pub(crate) mod io {
    use vstd::prelude::*;
    pub type Result<R> = core::result::Result<R, Error>;
    verus! {
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum ErrorKind { WouldBlock, Interrupted, Other }
    pub struct Error(pub ErrorKind);
    impl Error {
        pub fn kind(&self) -> (kind: ErrorKind)
            ensures kind == self.0,
        { match self.0 { ErrorKind::WouldBlock => ErrorKind::WouldBlock,
            ErrorKind::Interrupted => ErrorKind::Interrupted, ErrorKind::Other => ErrorKind::Other } }
        pub fn other(_: &str) -> Self { Self(ErrorKind::Other) }
    }
    }
}

verus! {
pub trait Watch {}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side { Read, Write }
#[derive(PartialEq, Eq)]
pub enum Kind { Worker, Local }

pub struct Seen { pub broken: bool, pub short: bool }
impl Seen {
    pub fn is_broken(&self) -> bool { self.broken }
    pub fn trusts_short(&self) -> bool { self.short }
}

pub struct Readiness { pub ready: bool }
impl Readiness {
    pub fn may_try(&self, _: Side) -> Option<Seen> {
        if self.ready { Some(Seen { broken: false, short: false }) } else { None }
    }
    pub fn nothing_left(&self, _: Side, _: Seen) {}
}

pub struct Home { pub kind: Kind, pub closed: bool, pub away: bool }
impl Home {
    pub fn is_closed(&self) -> bool { self.closed }
}
pub fn away(home: &Home) -> bool { home.away }

pub struct Place { pub home: Home, pub readiness: Arc<Readiness> }
pub struct Flag(pub bool);
impl Flag {
    pub fn load(&self, _: std::sync::atomic::Ordering) -> bool { self.0 }
}
pub struct Initial(pub bool);
impl Initial {
    pub fn get(&self) -> Option<()> { if self.0 { Some(()) } else { None } }
}
pub struct Io<S> {
    pub source: S,
    pub marked: bool,
    pub place: Initial,
    pub promoted: Flag,
    pub at: Place,
}
impl<S: Watch> Io<S> {
    pub fn get_ref(&self) -> &S { &self.source }
    pub fn looking(&self) -> (marked: bool) ensures marked == self.marked { self.marked }
    pub fn place(&self) -> io::Result<&Place> { Ok(&self.at) }
    pub fn place_after(&self, _: &Place) -> io::Result<Arc<Place>> {
        Ok(Arc::new(Place { home: Home { kind: Kind::Local, closed: false, away: false },
            readiness: Arc::new(Readiness { ready: false }) }))
    }
    pub fn promote(&self, _: &Place) -> io::Result<()> { Ok(()) }
}
}
