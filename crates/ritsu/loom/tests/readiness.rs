//! One descriptor and edge, with no competing reader. Publication
//! precedes notification and subscription serializes with delivery.
#![forbid(unsafe_code)]
use loom::{
    sync::{Arc, Mutex},
    thread,
};
include!("../../src/io/readiness_steps.rs");
// Some shared bodies serve only the macOS driver.
macro_rules! items { ($($i:item)*)=>{$(#[allow(dead_code)] $i)*}; }
readiness_steps!(items);
drain_steps!(items);
generation_steps!(items);

#[test]
fn a_new_edge_invalidates_a_short_read() {
    let drained = drain_read(0, 1, 2).unwrap();
    assert_eq!(report_read(drained, false), report_read(0, false));
    assert_ne!(report_read(drained, false), drained);
}

fn race(recheck: bool) {
    loom::model(move || {
        let token = next_token(0).unwrap();
        let ready = Arc::new(Mutex::new(false));
        let wait = Arc::new(Mutex::new(None));
        let remote = ready.clone();
        let list = wait.clone();
        let notify = thread::spawn(move || {
            *remote.lock().unwrap() = true;
            if directions(true, false, false).0 {
                let mut entry = list.lock().unwrap();
                if *entry == Some((token, false)) {
                    *entry = Some((token, true));
                }
            }
        });
        let first = *ready.lock().unwrap();
        let sleeping = if first {
            false
        } else {
            let mut current = None;
            assert_eq!(wait_if_registered(&mut current), None);
            *wait.lock().unwrap() = Some((token, false));
            current = Some(token);
            let second = recheck && *ready.lock().unwrap();
            !second && wait_if_registered(&mut current).is_some()
        };
        notify.join().unwrap();
        if sleeping {
            assert_eq!(*wait.lock().unwrap(), Some((token, true)), "missed edge")
        }
    })
}
#[test]
fn subscription_and_recheck_cannot_lose_a_persistent_edge() {
    race(true)
}
#[test]
#[should_panic(expected = "missed edge")]
fn missing_recheck_can_strand_reader() {
    race(false)
}

#[derive(Clone, Copy, PartialEq)]
enum Trial {
    Borrowed,
    Inline,
    NoComparison,
    LateSample,
    StaleClear,
}

fn retained_race(trial: Trial) {
    use loom::sync::atomic::AtomicUsize;
    loom::model(move || {
        let ready = Arc::new(Mutex::new(false));
        let reports = Arc::new(AtomicUsize::new(0));
        let queue = Arc::new(Mutex::new(None));
        let notify = {
            let ready = ready.clone();
            let reports = reports.clone();
            let queue = queue.clone();
            thread::spawn(move || {
                *ready.lock().unwrap() = true;
                reports.update(Ordering::AcqRel, Ordering::Acquire, advance_report);
                queue.lock().unwrap().take()
            })
        };
        let mut seen = reports.load(Ordering::Acquire);
        let empty = !*ready.lock().unwrap();
        if empty {
            // The driver can finish dispatch before the syscall returns to Rust.
            thread::yield_now();
            if trial == Trial::LateSample {
                seen = reports.load(Ordering::Acquire);
            }
            *queue.lock().unwrap() = Some(1);
            if trial == Trial::StaleClear {
                reports.store(seen, Ordering::Release);
            }
            let now = if trial == Trial::Inline {
                reports.fetch_add(0, Ordering::AcqRel)
            } else {
                reports.load(Ordering::Acquire)
            };
            if trial == Trial::NoComparison || unchanged(Some(seen), now) {
                assert_eq!(notify.join().unwrap(), Some(1), "lost report");
                return;
            }
            // A changed generation buys a real retry, not another quiet wait.
            assert!(*ready.lock().unwrap());
        }
        notify.join().unwrap();
    });
}

#[test]
fn report_requires_retry_or_delivery() {
    retained_race(Trial::Borrowed);
    retained_race(Trial::Inline);
}

#[test]
#[should_panic(expected = "lost report")]
fn ignoring_generation_loses_report() {
    retained_race(Trial::NoComparison);
}

#[test]
#[should_panic(expected = "lost report")]
fn sampling_after_miss_loses_report() {
    retained_race(Trial::LateSample);
}

#[test]
#[should_panic(expected = "lost report")]
fn clearing_newer_generation_loses_report() {
    retained_race(Trial::StaleClear);
}

// A confirmed empty retry left observer 1 installed. An unrelated wake
// polls with observer 2 while the driver detaches the queue for delivery.
fn idle_repoll(refresh: bool) {
    loom::model(move || {
        let queue = Arc::new(Mutex::new(Some(1)));
        let remote = queue.clone();
        let notify = thread::spawn(move || remote.lock().unwrap().take());
        let mut slot = Some(1);
        let mut reuse = true;
        let mut reads = 0;
        loop {
            if !std::mem::take(&mut reuse) {
                reads += 1;
                break;
            }
            let ticket = retry_interest(&mut slot, None::<()>).unwrap().unwrap();
            let mut entry = queue.lock().unwrap();
            if entry.is_some() {
                if refresh {
                    *entry = Some(2);
                }
                slot = Some(ticket);
                break;
            }
        }
        let delivered = notify.join().unwrap();
        if slot.is_some() {
            assert_eq!(reads, 0);
            assert_eq!(delivered, Some(2), "stranded replacement");
        } else {
            assert_eq!(reads, 1);
            assert_eq!(delivered, Some(1));
        }
    });
}

#[test]
fn idle_skip_refreshes_or_consumes_the_edge() {
    idle_repoll(true);
}

#[test]
#[should_panic(expected = "stranded replacement")]
fn idle_skip_without_refresh_can_strand_the_new_task() {
    idle_repoll(false);
}

#[test]
fn failure_before_or_after_listener_install_is_observable() {
    use loom::sync::atomic::{AtomicBool, Ordering};
    loom::model(|| {
        let terminal = Arc::new(AtomicBool::new(false));
        let queue = Arc::new(Mutex::new(None));
        let error = terminal.clone();
        let detached = queue.clone();
        let fail = thread::spawn(move || {
            error.store(true, Ordering::Release);
            detached.lock().unwrap().take()
        });
        let mut listener = None;
        let check = || terminal.load(Ordering::Acquire).then_some(5u8);
        let outcome = match retry_interest(&mut listener, check()) {
            Err(e) => Err(e),
            Ok(None) => {
                *queue.lock().unwrap() = Some(42);
                listener = Some(42);
                retry_interest(&mut listener, check())
            }
            Ok(Some(_)) => unreachable!(),
        };
        let notified = fail.join().unwrap();
        assert_eq!(retry_interrupted(check()), Err(5));
        match outcome {
            Ok(Some(ticket)) => assert_eq!(notified, Some(ticket)),
            Err(e) => assert_eq!(e, 5),
            Ok(None) => panic!("missing subscription"),
        }
    });
}

include!("../../src/io/edge_steps.rs");
edge_steps!(items);
#[test]
fn old_cancellation_cannot_detach_reused_slot() {
    loom::model(|| {
        let mut high = 0;
        let mut slot = None;
        let first = enroll(&mut high, &mut slot).unwrap();
        assert_eq!(exchange(&mut slot, first, 10), Ok(None));
        let state = Arc::new(Mutex::new(slot));
        let cancel = state.clone();
        let old = thread::spawn(move || detach_edge(&mut cancel.lock().unwrap(), first));
        let delivered = detach_edge(&mut state.lock().unwrap(), first);
        let id = enroll(&mut high, &mut state.lock().unwrap()).unwrap();
        assert_eq!(exchange(&mut state.lock().unwrap(), id, 20), Ok(None));
        let dropped = old.join().unwrap();
        assert!(matches!(
            (dropped, delivered),
            (Some(10), None) | (None, Some(10))
        ));
        assert_eq!(detach_edge(&mut state.lock().unwrap(), high), Some(20));
    });
}

shutdown_steps!(items);
#[test]
fn registration_cannot_acquire_an_idle_generation_after_detachment() {
    loom::model(|| {
        let worker = Arc::new(());
        let registry = Arc::new(Mutex::new(Some(worker.clone())));
        let other = registry.clone();
        let client = thread::spawn(move || other.lock().unwrap().clone());
        let stopped = {
            let mut entry = registry.lock().unwrap();
            if may_stop(Arc::strong_count(entry.as_ref().unwrap()), false, false) {
                entry.take();
                true
            } else {
                false
            }
        };
        let acquired = client.join().unwrap();
        assert_eq!(acquired.is_none(), stopped);
        assert!(is_stop(0));
        assert!(!is_stop(next_token(0).unwrap()));
    });
}

registry_steps!(items);

#[test]
fn stale_queue_entry_never_observes_the_successor() {
    loom::model(|| {
        let mut routes = std::collections::HashMap::new();
        let old = next_token(0).unwrap();
        publish(&mut routes, old, 12);
        let shared = Arc::new(Mutex::new(routes));
        let observer = shared.clone();
        let dispatch = thread::spawn(move || lookup(&observer.lock().unwrap(), old).copied());
        let new = next_token(old).unwrap();
        {
            let mut locked = shared.lock().unwrap();
            detach(&mut locked, old);
            publish(&mut locked, new, 34);
        }
        assert!(matches!(dispatch.join().unwrap(), None | Some(12)));
        let locked = shared.lock().unwrap();
        assert_eq!(lookup(&locked, old), None);
        assert_eq!(lookup(&locked, new), Some(&34));
    });
}

use loom::sync::atomic::{AtomicBool, Ordering};
#[path = "../../src/io/interrupt.rs"]
mod interrupt;

#[test]
fn remote_notification_is_claimed_or_has_an_interrupt() {
    loom::model(|| {
        let ready = Arc::new(interrupt::Ready::initial());
        assert!(ready.claim());
        let bit = ready.clone();
        let remote = thread::spawn(move || bit.notify(false));
        let before_wait = ready.claim();
        let sent = remote.join().unwrap();
        if !before_wait {
            assert!(sent && ready.claim());
        }
        assert!(!ready.claim());
        assert!(!ready.notify(true));
        assert!(!ready.notify(false));
        assert!(ready.claim());
    });
}

// The event represents causal delivery of a wake. A concurrent event
// from another source may arrive first and must not consume a later stop.
#[test]
fn a_delivered_shutdown_observes_the_published_stop() {
    loom::model(|| {
        let flag = Arc::new(AtomicBool::new(false));
        let event = Arc::new(AtomicBool::new(false));
        let publisher = {
            let flag = flag.clone();
            let event = event.clone();
            thread::spawn(move || {
                publish_stop(&flag);
                event.store(true, Ordering::Release);
            })
        };
        let delivered = event.load(Ordering::Acquire);
        let stopped = stop_requested(&flag);
        assert!(!delivered || stopped);
        publisher.join().unwrap();
        assert!(stop_requested(&flag));
    });
}
