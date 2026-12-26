// The SC state protects a single linear permission. BUSY means the
// winning caller holds it. EMPTY and FULL own the exact cell contents.
use vstd::prelude::*;
use vstd::atomic_ghost::*;
use vstd::cell::pcell::{PCell,PointsTo};
use vstd::modes::*;
include!("../src/atomic_slot_steps.rs");

macro_rules! checked_slot {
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
            struct_with_invariants! {
                struct AtomicSlot<T> {
                    state:AtomicU8<_,Option<PointsTo<Option<T>>>,_>,
                    data:PCell<Option<T>>,
                }
                spec fn wf(self)->bool {
                    invariant on state with (data) is (tag:u8, perm:Option<PointsTo<Option<T>>>) {
                        match perm {
                            Some(p) => p.id()==data.id() &&
                                tag==(if p.value().is_some() {1u8} else {0u8}),
                            None => tag==2,
                        }
                    }
                }
            }
            impl<T> AtomicSlot<T> {
                fn new()->(out:Self)
                    ensures out.wf(),
                {
                    let (data,Tracked(perm))=PCell::new(None);
                    let state=AtomicU8::new(Ghost(data),EMPTY,Tracked(Some(perm)));
                    AtomicSlot {state,data}
                }

                fn exchange(&$this,$next:Option<T>)->(out:Result<Option<T>,Option<T>>)
                    requires $this.wf(),
                    ensures match out {
                        Err(v)=>v==$next,
                        Ok(v)=>v.is_some()!=$next.is_some(),
                    },
                {
                    let ($expected,$after)=$choice;
                    let tracked token;
                    let $claim=atomic_with_ghost!(&$cas.state => compare_exchange($before,BUSY);
                        update was -> now;
                        ghost access => {
                            if was==$before {
                                token=access;
                                access=None;
                            } else {
                                token=None;
                            }
                        }
                    );
                    if $failed.is_err() {return Err($reject);}
                    let tracked mut permission=token.tracked_unwrap();
                    let ghost prior_contents=*permission.value();
                    let $prior=$cell.data.replace(Tracked(&mut permission),$value);
                    assert($prior==prior_contents && *permission.value()==$next);
                    atomic_with_ghost!(&$publish.state => store($state);
                        ghost access => {
                            if access.is_some() {
                                permission.is_exclusive(access.tracked_borrow());
                                assert(false);
                            }
                            access=Some(permission);
                        }
                    );
                    Ok($result)
                }
            }
        }
    };
}
atomic_slot_steps!(checked_slot);
fn main(){}
macro_rules! checked_api {
    (pub fn try_push(&$s:ident,$v:ident:T)->Result<(),T> $put:block
     pub fn try_pop(&$t:ident)->Option<T> $pop:block) => {
        verus! {
            impl<T> AtomicSlot<T> {
                fn try_push(&$s,$v:T)->(out:Result<(),T>)
                    requires $s.wf(),
                    ensures out.is_err() ==> out.unwrap_err()==$v,
                $put
                fn try_pop(&$t)->Option<T>
                    requires $t.wf(),
                $pop
            }
        }
    }
}
atomic_slot_api!(checked_api);
