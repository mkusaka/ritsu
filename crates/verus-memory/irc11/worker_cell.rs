// Check the successful slot exchange against the actual two-state
// choice and linear PCell ownership in the same iRC11 worker history.
include!("worker_steal.rs");
use vstd::cell::pcell::{PCell,PointsTo};
verus! {
spec fn exchanged(tag:Publish,op:Probe,next:Publish,put:bool)->bool {
    &&& accepted(op,tag,put) && committed(next)
    &&& next.value==orders::state(put).1
    &&& match op {
        Probe::Success(c)=>next.before==c.after && next.start.contains(c.end),
        Probe::Failure(_)=>false,
    }
}
}
#[allow(unused_macros)]
mod projected {
use super::*;
include!("../src/atomic_slot_steps.rs");
macro_rules! cell_exchange {
    ($empty:item $full:item $busy:item
    fn exchange(&$this:ident,$next:ident:Option<T>)->Result<Option<T>,Option<T>> {
        let ($expected:ident,$after:ident)=$choice:expr;
        let $claim:ident=$cas:ident.state.compare_exchange($before:ident,BUSY,Ordering::Acquire,Ordering::Relaxed);
        if $failed:ident.is_err(){return Err($reject:ident);}
        let $prior:ident=unsafe { replace_cell(&$cell:ident.data,$value:ident) };
        $publish:ident.state.store($state:ident,Ordering::Release);
        Ok($result:ident)
    }) => {
        verus! {
            $empty $full $busy
            pub(super) fn replace_owned<T>(storage:&PCell<Option<T>>,Tracked(token):Tracked<&mut PointsTo<Option<T>>>,
                    $next:Option<T>,Ghost(tag):Ghost<Publish>,Ghost(op):Ghost<Probe>,Ghost(done):Ghost<Publish>)
                    ->(out:Option<T>)
                requires storage.id()==old(token).id(),old(token).value().is_some()!=$next.is_some(),
                    exchanged(tag,op,done,$next.is_some()),
                ensures final(token).id()==storage.id(),*final(token).value()==$next,
                    out==*old(token).value(),out.is_some()!=$next.is_some(),
            {
                let ($expected,$after)=$choice;
                proof {
                    orders::state_pair($next.is_some());
                    assert(tag.value==$before);
                }
                let incoming=if cfg!(cell_loss_control) {None} else {$value};
                let $prior=storage.replace(Tracked(&mut *token),incoming);
                assert(done.value==$state);
                $result
            }
        }
    };
}
atomic_slot_steps!(cell_exchange);
}
use projected::replace_owned;

verus! {
struct Stage {
    old:Publish,
    write:Probe,
}
spec fn initialized_cell(stage:Stage,t:LeaseTrace,full:Publish)->bool {
    let view=t.mask[t.claim].end;
    &&& probe(stage.write,stage.old,true,view) && view.contains(stage.old.end)
    &&& committed(full) && full.value==orders::state(true).1
    &&& match stage.write {
        Probe::Failure(_)=>true,
        Probe::Success(c)=>full.before==c.after && full.start.contains(c.end),
    }
}
spec fn staged(stage:Stage,x:Theft)->bool {
    initialized_cell(stage,x.origin,x.full)
}
proof fn linked_cell(stage:Stage,x:Theft,d:LeaseTrace)
    requires shipped(x,d),staged(stage,x),
    ensures exchanged(stage.old,stage.write,x.full,true),exchanged(x.full,x.read,x.empty,false),
        landed(x,d),source(x.ready,ticket(x.origin.index),x.put,x.steal),
{
    must_win(stage.write,stage.old,true,x.origin.mask[x.origin.claim].end);
    stolen(x,d);
}

fn handoff<T>(storage:&PCell<Option<T>>,Tracked(token):Tracked<&mut PointsTo<Option<T>>>,
        task:T,Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>)
        ->(out:T)
    requires storage.id()==old(token).id(),old(token).value().is_none(),
        shipped(x,d),staged(stage,x),
    ensures final(token).id()==storage.id(),final(token).value().is_none(),
        out==task,landed(x,d),source(x.ready,ticket(x.origin.index),x.put,x.steal),
{
    proof {linked_cell(stage,x,d);}
    let previous=replace_owned(storage,Tracked(&mut *token),Some(task),Ghost(stage.old),
        Ghost(stage.write),Ghost(x.full));
    assert(previous.is_none());
    replace_owned(storage,Tracked(&mut *token),None,Ghost(x.full),Ghost(x.read),Ghost(x.empty)).unwrap()
}
}
