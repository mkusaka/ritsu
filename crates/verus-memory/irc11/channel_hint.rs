// One update in an advisory channel occupancy history. A Relaxed load
// can return either value. An independent causal edge can constrain the
// observation, but merely sampling an occupied queue cannot supply it.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;
include!("../../ritsu/src/occupancy_steps.rs");

macro_rules! weak_hint {
    ($sample:item
     fn store_hint($a:ident:&AtomicBool,$v:ident:bool) {
         $target:ident.store($value:ident,Ordering::Relaxed);
     }
     fn load_hint($b:ident:&AtomicBool)->bool {
         $source:ident.load(Ordering::Relaxed)
     }) => {
        verus! {
        proof fn sample_history(
            initial:AtomicPointsTo<bool>,flag:AtomicPointsTo<bool>,
            created:ThreadView,writer:ThreadView,published:ThreadView,
            reader:ThreadView,observed:ThreadView,release:ThreadView,acquire:ThreadView,
            message:ThreadView,seen:ThreadView,prior:bool,$v:bool,sample:bool,
            start:nat,store:nat,load:nat,
        )
            requires initial.hist().is_singleton(start,(prior,created)),
                initial.get_timestamp(writer)==Some(start),
                store_relaxed(initial,flag,writer,published,release,$value,store,message),
                load_relaxed(flag,reader,observed,acquire,sample,load,seen),
            ensures
                load==store || load==start,
                load==store ==> sample==$v && seen==message,
                load!=store ==> sample==prior && seen==created,
                (reader.contains(published) || cfg!(fresh_hint_control)) ==> load==store,
        {
            assert(flag.hist().contains_timestamp(load));
            history_insert_contains_timestamp_cases(initial.hist(),store,$value,message,load);
            if reader.contains(published) {
                flag.get_timestamp_monotonic(reader,published);
                assert(load==store);
            }
            if load==store {
                assert(flag.hist().get(load)==Some(($value,message)));
            } else {
                assert(initial.hist().get(load)==Some((prior,created)));
            }
        }
        }
    };
}
occupancy_steps!(weak_hint);
fn main() {}
