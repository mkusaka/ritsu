// A result slot belongs to the input position, even when completion
// order differs. A second completion cannot overwrite an earlier result.
use vstd::prelude::*;
include!("../src/future_steps.rs");
macro_rules! check {
    (fn store_result<T>($s:ident:&mut Option<T>,$v:ident:T)->bool $body:block) => {
        verus!{
            fn store_result<T>($s:&mut Option<T>,$v:T)->(ok:bool)
                ensures ok == old($s).is_none(),
                    *final($s)==(if ok {Some($v)} else {*old($s)}),
            $body
        }
    }
}
window_steps!(check);

verus! {
pub fn complete<T>(slots:&mut Vec<Option<T>>,i:usize,value:T)
    requires i<old(slots)@.len(), old(slots)@[i as int].is_none(),
    ensures final(slots)@ == old(slots)@.update(i as int,Some(value)),
{
    let slot=&mut slots[i];
    let accepted=store_result(slot,value);
    assert(accepted);
}
fn reverse_pair<T>(slots:&mut Vec<Option<T>>,first:usize,last:usize,a:T,b:T)
    requires first<last<old(slots)@.len(),
        old(slots)@[first as int].is_none(),old(slots)@[last as int].is_none(),
    ensures final(slots)@ == old(slots)@.update(first as int,Some(a)).update(last as int,Some(b)),
{
    let ghost original=slots@;
    complete(slots,last,b);
    complete(slots,first,a);
    assert(slots@ =~= original.update(first as int,Some(a)).update(last as int,Some(b)));
}
}
fn main(){}
