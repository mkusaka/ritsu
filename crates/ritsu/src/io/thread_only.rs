//! Targets without a native queue always use the reactor thread.
use std::{io, sync::Arc, task::Waker, time::Instant};

pub(crate) enum Driver {}
impl Driver {
    pub(crate) fn new() -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub(crate) fn parker(&self) -> &Arc<Parker> {
        match *self {}
    }
}

pub(crate) enum Parker {}
impl Parker {
    pub(crate) fn unpark(&self) {
        match *self {}
    }
}

pub(crate) enum Poller {}
impl Poller {
    pub(crate) fn new(driver: Driver) -> Self {
        match driver {}
    }
    pub(crate) fn parker(&self) -> &Arc<Parker> {
        match *self {}
    }
    pub(crate) fn park(&mut self) {
        match *self {}
    }
    pub(crate) fn turn(&mut self) -> bool {
        match *self {}
    }
}

pub(crate) struct Attending;
pub(crate) fn attend(_: Option<&Poller>) -> Attending {
    Attending
}

/// Timers of an owner. There is none here.
pub(super) enum Store {}
impl Store {
    pub(super) fn enroll(
        &self,
        _: Option<(Instant, u64)>,
        _: Instant,
        _: &Waker,
    ) -> Option<(Instant, u64)> {
        match *self {}
    }
    pub(super) fn withdraw(&self, _: (Instant, u64)) -> Option<Waker> {
        match *self {}
    }
}
pub(super) fn deadlines() -> Option<Arc<Store>> {
    None
}
