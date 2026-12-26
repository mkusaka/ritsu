// The queue uses only the leased path. This stronger SC check allows
// overlapping calls and proves the mismatch restoration is safe even
// when a competing caller was already using the slot.
include!("atomic_slot.rs");
macro_rules! checked_lease {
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
                fn exchange_held(&$this,$next:Option<T>)->(out:Result<Option<T>,Option<T>>)
                    requires $this.wf(),
                    ensures match out {
                        Err(x)=>x==$next,
                        Ok(x)=>x.is_some()!=$next.is_some(),
                    },
                {
                    let ($expected,$after)=$choice;
                    let tracked token;
                    let $claim=atomic_with_ghost!(&$a.state=>swap(BUSY);
                        ghost access=>{
                            token=access;
                            access=None;
                        }
                    );
                    if $seen!=$want {
                        if $wrong!=BUSY {
                            let tracked mut permission=token.tracked_unwrap();
                            atomic_with_ghost!(&$restore.state=>store($tag);
                                ghost access=>{
                                    if access.is_some() {
                                        permission.is_exclusive(access.tracked_borrow());
                                        assert(false);
                                    }
                                    access=Some(permission);
                                }
                            );
                        }
                        return Err($reject);
                    }
                    let tracked mut permission=token.tracked_unwrap();
                    let $prior=$p.data.replace(Tracked(&mut permission),$value);
                    atomic_with_ghost!(&$release.state=>store($state);
                        ghost access=>{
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
atomic_slot_steps!(checked_lease,leased);
