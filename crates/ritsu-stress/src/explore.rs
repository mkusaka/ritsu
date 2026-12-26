//! Random single-threaded exploration of an object and its reference model.

use crate::{note, Probe, Rng};
use std::{fmt::Debug, task::Poll};

/// An object under test together with a sequential model. The explorer polls
/// and drops the operations. The world compares each outcome with its model.
pub trait World<'a> {
    type Tag: Debug + Clone;
    type Out;
    /// The object outlives its operations and may keep or wake an earlier
    /// waker. Missed wakes of the latest one are found in any case.
    const KEEPS_WAKER: bool = false;

    /// Perform one random operation, or start pending ones.
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'a, Self::Tag, Self::Out>);
    /// An operation completed.
    fn ready(&mut self, tag: Self::Tag, out: Self::Out);
    /// A poll returned pending. Not called if it only ran out of budget.
    fn pending(&mut self, _tag: &Self::Tag) {}
    /// The future was dropped before it completed.
    fn cancelled(&mut self, _tag: Self::Tag, _polled: bool, _woken: bool) {}
    /// Whether the explorer may drop this operation now.
    fn may_cancel(&self, _tag: &Self::Tag, _woken: bool) -> bool {
        true
    }
    /// Invariants after every step.
    fn check(&mut self, _probes: &Probes<'a, Self::Tag, Self::Out>) {}
    /// Nothing is woken and every remaining operation is pending.
    fn idle(&mut self, _probes: &Probes<'a, Self::Tag, Self::Out>) {}
}

/// Operations in progress.
pub struct Probes<'a, G, O>(Vec<(G, Probe<'a, O>)>);

impl<'a, G: Debug + Clone, O> Probes<'a, G, O> {
    pub fn start(&mut self, tag: G, future: impl std::future::Future<Output = O> + 'a) {
        note(|| format!("start {tag:?}"));
        self.0.push((tag, Probe::new(future)));
    }
    pub fn iter(&self) -> impl Iterator<Item = (&G, &Probe<'a, O>)> {
        self.0.iter().map(|(tag, probe)| (tag, probe))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn poll<'a, W: World<'a>>(
    world: &mut W,
    probes: &mut Probes<'a, W::Tag, W::Out>,
    index: usize,
    fresh: bool,
    starve: bool,
) -> bool {
    let (tag, probe) = &mut probes.0[index];
    let result = if starve {
        probe.poll_starved(fresh)
    } else {
        probe.poll(fresh)
    };
    note(|| {
        let state = match result {
            Poll::Ready(_) => "ready",
            Poll::Pending if probe.starved() => "out of budget",
            Poll::Pending => "pending",
        };
        format!("poll {tag:?}, {state}")
    });
    match result {
        Poll::Ready(out) => {
            let (tag, probe) = probes.0.swap_remove(index);
            let stale = probe.stale_wakes();
            assert!(
                W::KEEPS_WAKER || stale == 0,
                "{tag:?} woke a replaced waker"
            );
            let kept = probe.retire();
            assert!(
                W::KEEPS_WAKER || kept == 0,
                "{tag:?} completed but keeps a waker"
            );
            world.ready(tag, out);
            true
        }
        Poll::Pending if probe.starved() => false,
        Poll::Pending => {
            let tag = tag.clone();
            world.pending(&tag);
            false
        }
    }
}

fn cancel<'a, W: World<'a>>(world: &mut W, probes: &mut Probes<'a, W::Tag, W::Out>, index: usize) {
    let (tag, probe) = &probes.0[index];
    let (polled, woken) = (probe.polled(), probe.polled() && probe.woken());
    if !world.may_cancel(tag, woken) {
        return;
    }
    note(|| format!("drop {tag:?}, woken {woken}"));
    let (tag, probe) = probes.0.swap_remove(index);
    let stale = probe.stale_wakes();
    assert!(
        W::KEEPS_WAKER || stale == 0,
        "{tag:?} woke a replaced waker"
    );
    let kept = probe.retire();
    assert!(
        W::KEEPS_WAKER || kept == 0,
        "{tag:?} was dropped but keeps a waker"
    );
    world.cancelled(tag, polled, woken);
}

/// Serve wakes until nothing is woken. Then poll the rest once more. A future
/// that completes at that point was ready without a wake.
fn settle<'a, W: World<'a>>(world: &mut W, rng: &mut Rng, probes: &mut Probes<'a, W::Tag, W::Out>) {
    note(|| "settle".into());
    let mut rounds = 0;
    loop {
        let woken: Vec<usize> = (0..probes.len())
            .filter(|&i| probes.0[i].1.woken())
            .collect();
        if woken.is_empty() {
            break;
        }
        rounds += 1;
        assert!(rounds < 100_000, "wakes never end");
        let index = woken[rng.below(woken.len())];
        let fresh = rng.chance(50);
        poll(world, probes, index, fresh, false);
        world.check(probes);
    }
    for index in (0..probes.len()).rev() {
        let tag = probes.0[index].0.clone();
        assert!(
            !poll(world, probes, index, true, false),
            "missed wake: {tag:?} was ready but its latest waker was not woken"
        );
        assert!(
            !probes.0[index].1.woken(),
            "{tag:?} woke itself while nothing changed"
        );
    }
    world.check(probes);
    world.idle(probes);
}

/// Run `steps` random steps, settle, and drop what is left in random order.
pub fn explore<'a, W: World<'a>>(world: &mut W, rng: &mut Rng, steps: usize) {
    let mut probes = Probes(Vec::new());
    // A mix that differs by case reaches both crowded and quiet states.
    let polls = rng.range(20, 60);
    let cancels = rng.range(0, 20);
    let starved = if rng.chance(50) { 25 } else { 0 };
    for _ in 0..steps {
        let choice = rng.below(100);
        if choice < polls && !probes.is_empty() {
            let woken: Vec<usize> = (0..probes.len())
                .filter(|&i| probes.0[i].1.woken())
                .collect();
            let index = if !woken.is_empty() && rng.chance(75) {
                woken[rng.below(woken.len())]
            } else {
                rng.below(probes.len())
            };
            let fresh = rng.chance(50);
            let starve = rng.chance(starved);
            poll(world, &mut probes, index, fresh, starve);
        } else if choice < polls + cancels && !probes.is_empty() {
            let index = rng.below(probes.len());
            cancel(world, &mut probes, index);
        } else if choice >= 97 {
            settle(world, rng, &mut probes);
        } else {
            world.step(rng, &mut probes);
        }
        world.check(&probes);
    }
    settle(world, rng, &mut probes);
    while !probes.is_empty() {
        let before = probes.len();
        let index = rng.below(before);
        cancel(world, &mut probes, index);
        if probes.len() == before {
            // The world refuses, so let the operation finish first.
            settle(world, rng, &mut probes);
        }
        world.check(&probes);
    }
}
