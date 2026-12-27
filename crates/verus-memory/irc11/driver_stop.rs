// The SC client lives in ritsu/proofs/registry.rs. Keep shared readiness
// clients free of PAtomic types when imported by weak-memory proofs.
// The idle registry permits one successful shutdown and never resets
// the stop bit. Kernel wake delivery is not itself a Rust synchronizes-with
// edge. Distinguish a causal wake from a concurrent unrelated notification.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;
include!("../../ritsu/src/io/readiness_steps.rs");

macro_rules! stop_client {
    ($admission:item $token:item
     fn publish_stop($s:ident:&AtomicBool) {$target:ident.store($value:expr,Ordering::Release);}
     fn stop_requested($r:ident:&AtomicBool)->bool {$read:ident.load(Ordering::Acquire)}) => {
        verus! {
        proof fn read_stop(
            initial:AtomicPointsTo<bool>,flag:AtomicPointsTo<bool>,
            created:ThreadView,writer:ThreadView,published:ThreadView,
            reader:ThreadView,observed:ThreadView,
            message:ThreadView,seen:ThreadView,
            start:nat,store:nat,load:nat,stopped:bool,
        )
            requires
                initial.hist().is_singleton(start,(false,created)),
                initial.get_timestamp(writer)==Some(start),
                store_release(initial,flag,writer,published,$value,store,message),
                load_acquire(flag,reader,observed,stopped,load,seen),
            ensures
                stopped ==> observed.contains(published),
                !stopped ==> load==start,
                (reader.contains(published) || cfg!(unrelated_wake_control)) ==> stopped,
        {
            assert(flag.hist().contains_timestamp(load));
            history_insert_contains_timestamp_cases(initial.hist(),store,$value,message,load);
            if reader.contains(published) {
                flag.get_timestamp_monotonic(reader,published);
                assert(load==store);
            }
            if load==store {
                assert(flag.hist().get(load)==Some(($value,message)));
                assert(seen==message);
            } else {
                assert(initial.hist().get(load)==Some((false,created)));
            }
        }
        }
    };
}
shutdown_steps!(stop_client);
fn main() {}
