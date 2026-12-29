//! A guard or handle that is `Send` or `Sync` for the wrong values lets safe code race. Here these
//! traits follow from the fields. This fails to compile if an `unsafe impl` or a changed field
//! grants too much. See docs/security-runtime.md.
use ritsu::{
    channel::{self, broadcast, oneshot, watch},
    future::FutureSet,
    sync::{Mutex, MutexGuard, OwnedMutexGuard, OwnedRwLockReadGuard, RwLock, RwLockReadGuard},
    Task,
};
use std::{cell::Cell, rc::Rc};

/// Two impls apply to a type with the trait, so the compiler cannot choose one.
macro_rules! not {
    ($trait:ident: $($type:ty),* $(,)?) => {$({
        trait Choose<A> {
            fn once() {}
        }
        impl<T> Choose<()> for T {}
        impl<T: $trait> Choose<u8> for T {}
        <$type as Choose<_>>::once();
    })*};
}

fn both<T: Send + Sync>() {}

#[test]
fn guards_and_handles_are_shared_only_as_far_as_their_values() {
    // Each thread may have it, but no two at a time.
    type One = Cell<u8>;
    not!(Sync: MutexGuard<'static, One>, OwnedMutexGuard<One>, RwLock<One>, FutureSet<One>);
    not!(Send: RwLock<One>, RwLockReadGuard<'static, One>, OwnedRwLockReadGuard<One>);
    // Receivers share one value.
    not!(Send: broadcast::Sender<One>, broadcast::Receiver<One>, watch::Sender<One>, watch::Receiver<One>);
    both::<(Mutex<One>, channel::Sender<One>, channel::Receiver<One>)>();

    // Only one thread may ever have it.
    type Local = Rc<()>;
    not!(Send: Mutex<Local>, MutexGuard<'static, Local>, FutureSet<Local>);
    not!(Send: channel::Sender<Local>, channel::Receiver<Local>);
    not!(Send: oneshot::Sender<Local>, oneshot::Receiver<Local>);
    not!(Sync: Mutex<Local>);
    // The future of this one stays with its executor.
    not!(Send: Task<()>);
}
