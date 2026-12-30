//! One publisher, one observer, one transition. Loom explores the model build;
//! Miri samples the same cut with native atomics. No kernel or eventual visibility.
#[cfg(not(miri))]
use {loom as model, ritsu_core_loom as core};
#[cfg(miri)]
use {ritsu_core_proto as core, std as model};

use core::{
    closing::{Phase, Stage},
    readiness::{Readiness, Side, Signs},
    term::Term,
};
use model::{
    sync::{atomic::AtomicBool, Arc},
    thread,
};
use std::sync::atomic::Ordering::Relaxed;

fn check<T: Default + Send + Sync + 'static>(publish: fn(&T), seen: fn(&T) -> bool, broken: bool) {
    let run = move || {
        let pair = Arc::new((T::default(), AtomicBool::new(false)));
        let writer = pair.clone();
        let handle = thread::spawn(move || {
            if !broken {
                writer.1.store(true, Relaxed);
            }
            publish(&writer.0);
            // Loom must expose the gap before join. Miri samples schedules,
            // so omit the late write there to make the control deterministic.
            if broken && !cfg!(miri) {
                thread::yield_now();
                writer.1.store(true, Relaxed);
            }
        });
        // Give the publisher a turn even when it reads before its first CAS.
        thread::yield_now();
        // Observe before join, but let Loom retire the writer before panicking.
        let stale = seen(&pair.0) && !pair.1.load(Relaxed);
        handle.join().unwrap();
        assert!(seen(&pair.0));
        assert!(
            !stale && pair.1.load(Relaxed),
            "publication without payload"
        );
    };
    #[cfg(not(miri))]
    loom::model(run);
    #[cfg(miri)]
    run();
}

macro_rules! publication {
    ($name:ident, $ty:ty, $publish:expr, $seen:expr) => {
        mod $name {
            use super::*;

            #[test]
            fn visible() {
                check::<$ty>($publish, $seen, false);
            }

            #[test]
            #[should_panic(expected = "publication without payload")]
            fn missing_prior_write() {
                check::<$ty>($publish, $seen, true);
            }
        }
    };
}

publication!(phase, Phase, |p| p.raise(Stage::Refusing), |p| {
    // A stale open is legal. A later look may not go back to Open.
    let open = p.seems_open();
    let changed = p.now() != Stage::Open;
    assert!(open || changed);
    changed
});
publication!(
    term,
    Term<()>,
    |t| {
        drop(t.end());
    },
    Term::is_over
);
publication!(
    edge,
    Readiness<()>,
    |r| {
        let _ = r.edge(Side::Read, Signs::default());
    },
    |r| r.may_try(Side::Read).is_some()
);
