//! The harness must notice the faults it is made for.

use ritsu_stress::{
    explore,
    harness::{note_wire, stress_traced},
    model, note, Ledger, Probe, Probes, Rng, World,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::poll_fn,
    panic::{catch_unwind, AssertUnwindSafe},
    process::Command,
    rc::Rc,
    task::{Poll, Waker},
};

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// Set the flag without a wake.
    MissedWake,
    /// Keep the waker of the first poll.
    StaleWaker,
    /// Leave the waker registered when a wait is dropped.
    KeptWaker,
}

#[derive(Default)]
struct State {
    open: Cell<bool>,
    wakers: RefCell<VecDeque<(usize, Waker)>>,
}
/// A gate with a selectable fault.
struct Gate {
    state: Rc<State>,
    fault: Fault,
    next: usize,
}
struct Leave(Rc<State>, usize, Fault);
impl Drop for Leave {
    fn drop(&mut self) {
        if self.2 != Fault::KeptWaker {
            self.0.wakers.borrow_mut().retain(|(id, _)| *id != self.1);
        }
    }
}
impl World<'static> for Gate {
    type Tag = usize;
    type Out = ();
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, usize, ()>) {
        if rng.chance(80) {
            self.next += 1;
            let (state, id, fault) = (self.state.clone(), self.next, self.fault);
            let leave = Leave(state.clone(), id, fault);
            probes.start(id, async move {
                let _leave = leave;
                poll_fn(|cx| {
                    if state.open.get() {
                        return Poll::Ready(());
                    }
                    let mut wakers = state.wakers.borrow_mut();
                    let known = wakers.iter().position(|(other, _)| *other == id);
                    match known {
                        Some(_) if fault == Fault::StaleWaker => {}
                        Some(index) => wakers[index].1.clone_from(cx.waker()),
                        None => wakers.push_back((id, cx.waker().clone())),
                    }
                    Poll::Pending
                })
                .await
            });
        } else {
            self.state.open.set(true);
            if self.fault != Fault::MissedWake {
                let wakers = std::mem::take(&mut *self.state.wakers.borrow_mut());
                wakers.into_iter().for_each(|(_, waker)| waker.wake());
            }
        }
    }
    fn ready(&mut self, _: usize, (): ()) {
        assert!(self.state.open.get());
    }
}

/// The message of the first failure among some seeds.
fn hunt(fault: Fault) -> Option<String> {
    (0..200).find_map(|seed| {
        let mut world = Gate {
            state: Rc::default(),
            fault,
            next: 0,
        };
        let run = || explore(&mut world, &mut Rng::new(seed), 30);
        let payload = catch_unwind(AssertUnwindSafe(run)).err()?;
        Some(payload.downcast_ref::<String>().unwrap().clone())
    })
}

#[test]
fn explorer_finds_wake_faults() {
    assert_eq!(hunt(Fault::None), None);
    let missed = hunt(Fault::MissedWake).unwrap();
    assert!(missed.contains("missed wake"), "{missed}");
    let stale = hunt(Fault::StaleWaker).unwrap();
    assert!(stale.contains("wake"), "{stale}");
    let kept = hunt(Fault::KeptWaker).unwrap();
    assert!(kept.contains("keeps a waker"), "{kept}");
}

#[test]
fn probe_tells_latest_from_replaced() {
    let slot = Rc::new(RefCell::new(None));
    let inner = slot.clone();
    let mut probe = Probe::new(poll_fn(move |cx| {
        inner.borrow_mut().get_or_insert_with(|| cx.waker().clone());
        Poll::<()>::Pending
    }));
    assert!(probe.woken() && !probe.polled());
    assert!(probe.poll(true).is_pending());
    assert!(!probe.woken());
    assert!(probe.poll(true).is_pending());
    slot.borrow().as_ref().unwrap().wake_by_ref();
    assert_eq!((probe.woken(), probe.stale_wakes()), (false, 1));
    assert_eq!(probe.retire(), 1);
    drop(slot);
}

#[test]
fn ledger_finds_leaks() {
    let ledger = Ledger::new();
    drop(ledger.token());
    ledger.verify();
    std::mem::forget(ledger.token());
    assert_eq!(ledger.alive(), [1]);
    assert!(catch_unwind(|| ledger.verify()).is_err());
}

/// Run one of the fixtures below in a process of its own.
fn fixture(name: &str, settings: &[(&str, &str)]) -> (bool, String) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", name, "--ignored"]);
    for name in ["SEED", "REPEAT", "STEPS", "BASE", "SECS", "HANG_SECS"] {
        command.env_remove(format!("RITSU_STRESS_{name}"));
    }
    command.envs(settings.iter().copied());
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    (output.status.success(), text)
}

fn seed(text: &str) -> &str {
    let (_, rest) = text.split_once("RITSU_STRESS_SEED=").expect(text);
    rest.split_whitespace().next().unwrap()
}

#[test]
fn failures_report_a_seed_that_replays() {
    let (passed, text) = fixture("fixture_model", &[]);
    assert!(!passed);
    assert!(text.contains("fails from 7 steps"), "{text}");
    let settings = [
        ("RITSU_STRESS_SEED", seed(&text)),
        ("RITSU_STRESS_STEPS", "7"),
    ];
    let (passed, again) = fixture("fixture_model", &settings);
    assert!(!passed && again.contains("step 6"), "{again}");
    let settings = [settings[0], ("RITSU_STRESS_STEPS", "6")];
    assert!(fixture("fixture_model", &settings).0);
}

#[test]
fn watchdog_ends_a_hang() {
    let (passed, text) = fixture(
        "fixture_hang",
        &[
            ("RITSU_STRESS_HANG_SECS", "1"),
            ("RITSU_STRESS_IO", "worker"),
            ("RITSU_STRESS_TCP", "0"),
        ],
    );
    assert!(!passed);
    assert!(text.contains("HANG in fixture_hang"), "{text}");
    assert!(
        text.contains("RITSU_STRESS_IO=worker RITSU_STRESS_TCP=0"),
        "{text}"
    );
    assert_eq!(
        text.contains("--features test-clock"),
        cfg!(feature = "test-clock")
    );
    assert!(!text.contains("first operation"), "{text}");
    assert_eq!(text.matches("waiting for the peer").count(), 300);
    assert_eq!(text.matches("wire progress").count(), 300);
    seed(&text).parse::<u64>().unwrap();
}

#[test]
#[ignore = "fixture that fails on purpose"]
fn fixture_model() {
    model("fixture_model", 20, |rng, steps| {
        for step in 0..steps {
            ritsu_stress::note(|| format!("step {step}"));
            rng.next_u64();
            assert!(step < 6);
        }
    });
}

#[test]
#[ignore = "fixture that hangs on purpose"]
fn fixture_hang() {
    stress_traced("fixture_hang", |_| {
        note(|| "first operation".into());
        for _ in 0..300 {
            note(|| "waiting for the peer".into());
        }
        for _ in 0..301 {
            note_wire(|| "wire progress".into());
        }
        loop {
            std::thread::park();
        }
    });
}
