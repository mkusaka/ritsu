// Exact value refinement for a user that already owns an exclusive
// lease. The concurrent PCell permission proof is in atomic_slot.rs.
use vstd::prelude::*;
use vstd::atomic::{PAtomicU8,PermissionU8};
use vstd::cell::pcell::{PCell,PointsTo};
include!("../src/atomic_slot_steps.rs");
macro_rules! checked_exclusive {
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
            pub struct AtomicSlot<T> {
                state:PAtomicU8,
                data:PCell<Option<T>>,
                tag:Tracked<PermissionU8>,
                access:Tracked<PointsTo<Option<T>>>,
            }
            impl<T> AtomicSlot<T> {
                pub closed spec fn value(&self)->Option<T> {
                    *self.access@.value()
                }
                pub closed spec fn wf(&self)->bool {
                    &&& self.tag@.id()==self.state.id()
                    &&& self.access@.id()==self.data.id()
                    &&& self.tag@.value()==if self.value().is_some() {FULL}else{EMPTY}
                }
                pub fn new()->(out:Self)
                    ensures out.wf(), out.value().is_none(),
                {
                    let (data,access)=PCell::new(None);
                    let (state,tag)=PAtomicU8::new(EMPTY);
                    AtomicSlot {state,data,tag,access}
                }
                fn exchange(&mut $this,$next:Option<T>)->(out:Result<Option<T>,Option<T>>)
                    requires old($this).wf(),
                    ensures final($this).wf(), if old($this).value().is_some()==$next.is_some() {
                        out==Err($next) && final($this).value()==old($this).value()
                    } else {
                        out==Ok(old($this).value()) && final($this).value()==$next
                    },
                {
                    let ($expected,$after)=$choice;
                    let $claim=$cas.state.compare_exchange(Tracked($cas.tag.borrow_mut()),$before,BUSY);
                    if $failed.is_err() {return Err($reject);}
                    let $prior=$cell.data.replace(Tracked($cell.access.borrow_mut()),$value);
                    $publish.state.store(Tracked($publish.tag.borrow_mut()),$state);
                    Ok($result)
                }
            }
        }
    };
}
atomic_slot_steps!(checked_exclusive);
macro_rules! exclusive_api {
    (pub fn try_push(&$s:ident,$v:ident:T)->Result<(),T> $put:block
     pub fn try_pop(&$t:ident)->Option<T> $pop:block) => {
        verus! {
            impl<T> AtomicSlot<T> {
                pub fn try_push(&mut $s,$v:T)->(out:Result<(),T>)
                    requires old($s).wf(),
                    ensures final($s).wf(),
                        if old($s).value().is_none() {out.is_ok() && final($s).value()==Some($v)}
                        else {out==Err($v) && final($s).value()==old($s).value()},
                $put
                pub fn try_pop(&mut $t)->(out:Option<T>)
                    requires old($t).wf(),
                    ensures final($t).wf(), out==old($t).value(),final($t).value().is_none(),
                $pop
            }
        }
    }
}
atomic_slot_api!(exclusive_api);
// InlineQueue holds the slot lease and calls the swap path, including
// the tag restoration branch. Keep the public CAS proof independent.
macro_rules! exclusive_lease {
    ($empty:item $full:item $busy:item
    fn exchange_held(&$this:ident,$next:ident:Option<T>)->Result<Option<T>,Option<T>> {
        let ($expected:ident,$after:ident)=$choice:expr;
        let $claim:ident=$a:ident.state.swap(BUSY,Ordering::Acquire);
        if $seen:ident!=$want:ident {
            if $wrong:ident!=BUSY { $restore:ident.state.store($tag:ident,Ordering::Release); }
            return Err($reject:ident);
        }
        let $prior:ident=unsafe { replace_cell(&$p:ident.data,$value:ident) };
        $release:ident.state.store($state:ident,Ordering::Release);
        Ok($result:ident)
    }) => {
        verus! {
            impl<T> AtomicSlot<T> {
                pub fn exchange_held(&mut $this,$next:Option<T>)->(out:Result<Option<T>,Option<T>>)
                    requires old($this).wf(),
                    ensures final($this).wf(), if old($this).value().is_some()==$next.is_some() {
                        out==Err($next) && final($this).value()==old($this).value()
                    } else {
                        out==Ok(old($this).value()) && final($this).value()==$next
                    },
                {
                    let ($expected,$after)=$choice;
                    let $claim=$a.state.swap(Tracked($a.tag.borrow_mut()),BUSY);
                    if $seen!=$want {
                        if $wrong!=BUSY {
                            $restore.state.store(Tracked($restore.tag.borrow_mut()),$tag);
                        }
                        assert($this.wf());
                        return Err($reject);
                    }
                    let $prior=$p.data.replace(Tracked($p.access.borrow_mut()),$value);
                    $release.state.store(Tracked($release.tag.borrow_mut()),$state);
                    Ok($result)
                }
            }
        }
    };
}
atomic_slot_steps!(exclusive_lease,leased);
fn main(){}
