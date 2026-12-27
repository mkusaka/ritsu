//! Many pending operations on one thread, polled in a chosen order.
use crate::{
    subject::{judge, Call},
    Generate, History, Ledger, OpId, Rng, Spec, Subject,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

const SLOTS: usize = crate::CLIENTS;

#[derive(Clone, Debug)]
pub(crate) enum Step<O> {
    // Replace whatever the slot held. Polled at once, or not yet.
    Start(usize, O, bool),
    // Poll again, with or without a wake.
    Poll(usize),
    Drop(usize),
    // Poll until no wake is left. What stays pending has to wait.
    Settle,
}

pub(crate) fn generate<S: Generate>(rng: &mut Rng, initial: &S, length: usize) -> Vec<Step<S::Op>> {
    (0..length)
        .map(|serial| {
            let slot = rng.below(SLOTS);
            match rng.below(20) {
                0..=9 => {
                    let op = initial.op_of(rng, serial as u32, slot);
                    Step::Start(slot, op, rng.chance(90))
                }
                10..=16 => Step::Poll(slot),
                17 | 18 => Step::Drop(slot),
                _ => Step::Settle,
            }
        })
        .collect()
}

#[derive(Default)]
struct Flag(AtomicBool);
impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Slot<'a, S: Spec> {
    op: &'a S::Op,
    call: Call<'a, S::Ret>,
    id: Option<OpId>,
    woken: Arc<Flag>,
}

pub(crate) fn run<S: Spec, A: Subject<S>>(
    initial: &S,
    steps: &[Step<S::Op>],
) -> Result<(), String> {
    let ledger = Ledger::default();
    let subject = A::new(initial, &ledger);
    let mut history = History::default();
    let mut slots: [Option<Slot<'_, S>>; SLOTS] = std::array::from_fn(|_| None);
    for step in steps.iter().chain([&Step::Settle]) {
        match step {
            Step::Start(slot, op, now) => {
                drop_slot(&mut slots[*slot], &mut history);
                slots[*slot] = Some(Slot {
                    op,
                    call: subject.start(op),
                    id: None,
                    woken: Arc::default(),
                });
                if *now {
                    poll_slot(&mut slots[*slot], &mut history);
                }
            }
            Step::Poll(slot) => poll_slot(&mut slots[*slot], &mut history),
            Step::Drop(slot) => drop_slot(&mut slots[*slot], &mut history),
            Step::Settle => {
                settle(&mut slots, &mut history)?;
                let mut now = history.clone();
                for id in slots.iter().flatten().filter_map(|slot| slot.id) {
                    now.stuck(id);
                }
                crate::check(initial, &now).map_err(|violation| violation.to_string())?;
            }
        }
    }
    for slot in &mut slots {
        drop_slot(slot, &mut history);
    }
    drop(slots);
    drop(subject);
    judge(initial, &history, &ledger)
}

fn settle<S: Spec>(
    slots: &mut [Option<Slot<'_, S>>; SLOTS],
    history: &mut History<S::Op, S::Ret>,
) -> Result<(), String> {
    for _ in 0..100 {
        let ready = |slot: &Slot<'_, S>| slot.woken.0.load(Ordering::Relaxed);
        let Some(slot) = slots
            .iter_mut()
            .find(|slot| slot.as_ref().is_some_and(ready))
        else {
            return Ok(());
        };
        poll_slot(slot, history);
    }
    Err(format!("operations wake each other forever\n{history}"))
}

fn poll_slot<S: Spec>(slot: &mut Option<Slot<'_, S>>, history: &mut History<S::Op, S::Ret>) {
    let Some(call) = slot else { return };
    let woken = call.woken.0.swap(false, Ordering::Relaxed);
    let (id, start) = match call.id {
        Some(id) => (id, history.now()),
        None => {
            let id = history.begin(call.op.clone());
            (id, history.start(id))
        }
    };
    call.id = Some(id);
    let waker = Waker::from(call.woken.clone());
    match call.call.as_mut().poll(&mut Context::from_waker(&waker)) {
        Poll::Pending => history.pending(id, start, woken),
        Poll::Ready(ret) => {
            history.ready(id, start, ret);
            *slot = None;
        }
    }
}

fn drop_slot<S: Spec>(slot: &mut Option<Slot<'_, S>>, history: &mut History<S::Op, S::Ret>) {
    let Some(Slot { call, id, .. }) = slot.take() else {
        return;
    };
    let start = history.now();
    drop(call);
    // An operation that was never polled has not started.
    if let Some(id) = id {
        history.dropped(id, start);
    }
}
