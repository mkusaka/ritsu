//! The sender leaves the mutex for exactly one synchronous poll.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct SendSlot<S, W> {
    pub(super) available: Option<S>,
    pub(super) waiting: Option<W>,
    pub(super) notify: bool,
}

#[cfg(verus_only)]
verus! {
pub(super) uninterp spec fn idle<S>(s: S) -> bool;
pub(super) uninterp spec fn listeners<S: Fanout>(s: S) -> S::Listeners;
pub(super) open spec fn clean<S,W>(s: SendSlot<S,W>) -> bool {
    s.available.is_some() ==> s.waiting.is_none() && !s.notify
}
pub(super) open spec fn taken<S,W>(s: SendSlot<S,W>, w: W) -> SendSlot<S,W> {
    SendSlot { available: None, waiting: if s.available.is_some() { None } else { Some(w) }, notify: s.notify }
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Fanout {
    type Listeners;
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait SendState: Fanout + Sized {
    // A handle to the fan-out, not a user waker.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == listeners(*self)))]
    fn listeners(&self) -> Self::Listeners;

    #[cfg_attr(verus_only, verus_spec(r => ensures r == idle(*self)))]
    fn idle(&self) -> bool;
}

#[cfg_attr(verus_only, verus_verify)]
impl<S: SendState, W> SendSlot<S, W> {
    #[cfg_attr(verus_only, verus_spec(r => ensures r.available == Some(sender), clean(r)))]
    pub(super) fn new(sender: S) -> Self {
        Self {
            available: Some(sender),
            waiting: None,
            notify: false,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures
        r == (self.available.is_some() && idle(self.available.unwrap()))))]
    pub(super) fn extractable(&self) -> bool {
        match &self.available {
            Some(sender) => sender.idle(),
            None => false,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => requires clean(self), self.available.is_some(), idle(self.available.unwrap()),
        ensures Some(r) == self.available, idle(r)))]
    pub(super) fn extract(self) -> S {
        self.available.unwrap()
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == old(self).available,
        final(self).available.is_none(), final(self).waiting == old(self).waiting,
        final(self).notify == old(self).notify))]
    pub(super) fn probe(&mut self) -> Option<S> {
        self.available.take()
    }

    // The sender could have come back while the caller cloned its waker.
    #[cfg_attr(verus_only, verus_spec(r => requires clean(*old(self)), ensures
        r.0 == old(self).available, *final(self) == taken(*old(self), waker),
        r.1 == if r.0.is_some() { Some(waker) } else { old(self).waiting }))]
    pub(super) fn claim_or_wait(&mut self, waker: W) -> (Option<S>, Option<W>) {
        match self.probe() {
            Some(sender) => (Some(sender), Some(waker)),
            None => {
                let old = self.waiting.take();
                self.waiting = Some(waker);
                (None, old)
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => requires clean(*old(self)), ensures
        final(self).available == old(self).available, final(self).waiting == old(self).waiting,
        final(self).notify == old(self).available.is_none(),
        r == if old(self).available.is_some() { Some(listeners(old(self).available.unwrap())) } else { None }))]
    pub(super) fn fail(&mut self) -> Option<S::Listeners> {
        if let Some(sender) = &self.available {
            Some(sender.listeners())
        } else {
            self.notify = true;
            None
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => requires old(self).available.is_none(), old(held).is_some(), ensures
        final(self).available == *old(held), final(held).is_none(), clean(*final(self)),
        r.0 == old(self).waiting,
        r.1 == if old(self).notify { Some(listeners(old(held).unwrap())) } else { None }))]
    pub(super) fn restore(&mut self, held: &mut Option<S>) -> (Option<W>, Option<S::Listeners>) {
        self.available = held.take();
        let waiting = self.waiting.take();
        let notify = if self.notify {
            self.notify = false;
            Some(self.available.as_ref().unwrap().listeners())
        } else {
            None
        };
        (waiting, notify)
    }
}

// Observe both under sender then session; never cache a negative observation.
#[cfg_attr(verus_only, verus_spec(skip => requires clean(*slot), ensures
    skip == (slot.available.is_some() && idle(slot.available.unwrap()) && super::output::queued(*conn).len() == 0),
    skip ==> slot.waiting.is_none() && !slot.notify))]
pub(super) fn skip_push<S: SendState, W, C: super::output::Queue>(
    slot: &SendSlot<S, W>,
    conn: &C,
) -> bool {
    slot.extractable() && !conn.wants_write()
}

#[cfg(verus_only)]
verus! {
// Per-call observations: the protected value at acquisition / release, not
// a promise that another caller cannot acquire immediately after unlock.
pub(super) uninterp spec fn state<G: SlotTypes>(g: G) -> SendSlot<G::Sender, G::Waiter>;
pub(super) uninterp spec fn recheck<G: SlotTypes>(g: G) -> SendSlot<G::Sender, G::Waiter>;
pub(super) uninterp spec fn locked<G>(g: G) -> bool;
pub(super) enum Event<W,L> { Unlock, Clone(W), Retire(W), Notify(L), Wake(W) }
pub(super) uninterp spec fn log<G: SlotTypes>(g: G) -> Seq<Event<G::Waiter, <G::Sender as Fanout>::Listeners>>;
pub(super) open spec fn delivery<W,L>(w: Option<W>, n: Option<L>) -> Seq<Event<W,L>> {
    (if n.is_some() { seq![Event::Notify(n.unwrap())] } else { seq![] })
    + (if w.is_some() { seq![Event::Wake(w.unwrap())] } else { seq![] })
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait SlotTypes {
    type Sender: SendState;
    type Waiter;
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Gate: SlotTypes + Sized {
    #[cfg_attr(verus_only, verus_spec(s => requires !locked(*old(self)), ensures
        *s == state(*old(self)), *final(s) == state(*final(self)),
        locked(*final(self)), recheck(*final(self)) == recheck(*old(self)), log(*final(self)) == log(*old(self))))]
    fn lock(&mut self) -> &mut SendSlot<Self::Sender, Self::Waiter>;

    #[cfg_attr(verus_only, verus_spec(requires locked(*old(self)), clean(state(*old(self))), ensures
        !locked(*final(self)), state(*final(self)) == state(*old(self)),
        recheck(*final(self)) == recheck(*old(self)), log(*final(self)) == log(*old(self)).push(Event::Unlock)))]
    fn unlock(&mut self);

    #[cfg_attr(verus_only, verus_spec(r => requires !locked(*old(self)), ensures
        r == *w, !locked(*final(self)), clean(state(*final(self))),
        state(*final(self)) == recheck(*old(self)), log(*final(self)) == log(*old(self)).push(Event::Clone(*w))))]
    fn duplicate(&mut self, w: &Self::Waiter) -> Self::Waiter;

    #[cfg_attr(verus_only, verus_spec(requires !locked(*old(self)), ensures
        !locked(*final(self)), state(*final(self)) == state(*old(self)),
        log(*final(self)) == log(*old(self)).push(Event::Retire(w))))]
    fn retire(&mut self, w: Self::Waiter);

    #[cfg_attr(verus_only, verus_spec(requires !locked(*old(self)), ensures
        !locked(*final(self)), state(*final(self)) == state(*old(self)),
        log(*final(self)) == log(*old(self)).push(Event::Wake(w))))]
    fn wake(&mut self, w: Self::Waiter);

    #[cfg_attr(verus_only, verus_spec(requires !locked(*old(self)), ensures
        !locked(*final(self)), state(*final(self)) == state(*old(self)),
        log(*final(self)) == log(*old(self)).push(Event::Notify(n))))]
    fn broadcast(&mut self, n: <Self::Sender as Fanout>::Listeners);
}

#[cfg_attr(verus_only, verus_spec(r => requires !locked(*old(g)), clean(state(*old(g))), ensures
    !locked(*final(g)), clean(state(*final(g))),
    if state(*old(g)).available.is_some() {
        r == state(*old(g)).available && state(*final(g)) == taken(state(*old(g)), *w)
        && log(*final(g)) == log(*old(g)).push(Event::Unlock)
    } else {
        let before = recheck(*old(g));
        clean(before) && r == before.available
        && state(*final(g)) == taken(before,*w)
        && log(*final(g)) == log(*old(g)).push(Event::Unlock).push(Event::Clone(*w)).push(Event::Unlock)
            + if r.is_some() { seq![Event::Retire(*w)] } else if before.waiting.is_some() {
                seq![Event::Retire(before.waiting.unwrap())] } else { seq![] }
    }))]
pub(super) fn acquire<G: Gate>(g: &mut G, w: &G::Waiter) -> Option<G::Sender> {
    let sender = g.lock().probe();
    finish_acquire(g, w, sender)
}

#[cfg_attr(verus_only, verus_spec(r => requires locked(*old(g)), state(*old(g)).available.is_none(),
    sender.is_some() ==> state(*old(g)).waiting.is_none() && !state(*old(g)).notify,
    ensures !locked(*final(g)), clean(state(*final(g))),
    if sender.is_some() {
        r == sender && state(*final(g)) == state(*old(g))
        && log(*final(g)) == log(*old(g)).push(Event::Unlock)
    } else {
        let before = recheck(*old(g));
        clean(before) && r == before.available && state(*final(g)) == taken(before,*w)
        && log(*final(g)) == log(*old(g)).push(Event::Unlock).push(Event::Clone(*w)).push(Event::Unlock)
            + if r.is_some() { seq![Event::Retire(*w)] } else if before.waiting.is_some() {
                seq![Event::Retire(before.waiting.unwrap())] } else { seq![] }
    }))]
pub(super) fn finish_acquire<G: Gate>(
    g: &mut G,
    w: &G::Waiter,
    sender: Option<G::Sender>,
) -> Option<G::Sender> {
    g.unlock();
    if sender.is_some() {
        return sender;
    }
    let waker = g.duplicate(w);
    let (sender, unused) = g.lock().claim_or_wait(waker);
    g.unlock();
    if let Some(old) = unused {
        g.retire(old);
    }
    sender
}

#[cfg_attr(verus_only, verus_spec(requires !locked(*old(g)), state(*old(g)).available.is_none(), old(held).is_some(),
    ensures !locked(*final(g)), clean(state(*final(g))), final(held).is_none(),
        state(*final(g)).available == *old(held),
        log(*final(g)) == log(*old(g)).push(Event::Unlock) + delivery(state(*old(g)).waiting,
            if state(*old(g)).notify { Some(listeners(old(held).unwrap())) } else { None })))]
pub(super) fn release<G: Gate>(g: &mut G, held: &mut Option<G::Sender>) {
    let (waiting, notify) = g.lock().restore(held);
    g.unlock();
    if let Some(n) = notify {
        g.broadcast(n);
    }
    if let Some(w) = waiting {
        g.wake(w);
    }
}

#[cfg_attr(verus_only, verus_spec(requires !locked(*old(g)), clean(state(*old(g))), ensures
    !locked(*final(g)), state(*final(g)).available == state(*old(g)).available,
    state(*final(g)).waiting == state(*old(g)).waiting,
    state(*final(g)).notify == (state(*old(g)).notify || (failed && state(*old(g)).available.is_none())),
    log(*final(g)) == if failed { log(*old(g)).push(Event::Unlock) + delivery(None,
        if state(*old(g)).available.is_some() { Some(listeners(state(*old(g)).available.unwrap())) } else { None })
    } else { log(*old(g)) }))]
pub(super) fn report<G: Gate>(g: &mut G, failed: bool) {
    if !failed {
        return;
    }
    let notify = g.lock().fail();
    g.unlock();
    if let Some(n) = notify {
        g.broadcast(n);
    }
}
