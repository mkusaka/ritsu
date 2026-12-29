#![feature(proc_macro_hygiene)]
include!("support/drain_batch.rs");
#[path = "../src/uring/recovery_steps.rs"]
mod recovery_steps;
use recovery_steps::{Loan, Observed, detached, disconnect, survivor};

// Closing every observer is independent of how many kernel receipts arrive.
// The slot image is the induction hypothesis for another arbitrary window.
#[verus_spec(
    with Tracked(log): Tracked<&mut Observed>
    requires old(log).tags.is_empty(), !old(log).marker,
        forall|j:int| 0 <= j < old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j].unwrap().token < u64::MAX,
        forall|r:Option<R>| #[trigger] abandon.requires((r,)),
        forall|x:Loan<F,B,R>, rc:i32| #[trigger] finish.requires((x,rc)),
        forall|x:Loan<F,B,R>| #[trigger] release.requires((x,)),
    ensures final(slots).len() == old(slots).len(),
        forall|j:int| 0 <= j < old(slots).len() ==> #[trigger] final(slots)@[j] ==
            if armed && final(log).marker { None }
            else { detached(survivor(old(slots)@[j], j, final(log).tags)) },
        forall|j:int| 0 <= j < old(slots).len() && (#[trigger] final(slots)@[j]).is_some() ==> {
            let live = final(slots)@[j].unwrap();
            &&& old(slots)@[j].is_some()
            &&& live.token == old(slots)@[j].unwrap().token < u64::MAX
            &&& live.data == old(slots)@[j].unwrap().data
            &&& live.reply.is_none()
        },
)]
fn abandoned<F,B,R,S:Iterator<Item=(u64,i32)>>(slots:&mut [Option<Loan<F,B,R>>], armed:bool, events:&mut S,
    abandon:impl Fn(Option<R>), finish:impl Fn(Loan<F,B,R>,i32), release:impl Fn(Loan<F,B,R>)) {
    disconnect(slots,abandon);
    proof_decl! { let ghost frozen = slots@; }
    proof_with! { Tracked(log) }
    let _count = recovery_steps::reap(slots,armed,events,finish,release);
    proof! {
        assert forall|j:int| 0 <= j < old(slots).len() implies #[trigger] slots@[j] ==
            if armed && log.marker { None }
            else { detached(survivor(old(slots)@[j], j, log.tags)) } by {
            assert(frozen[j] == detached(old(slots)@[j]));
        }
    }
}
