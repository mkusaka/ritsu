// A private queue lease carries the last tag view. The unconditional
// RMW returns the observed byte, so there is no failed-CAS premise.
include!("inline_board.rs");
verus! {
proof fn held_tag<T>(r:&Right<T>,q:&Slot<T>,c:Rmw<u8>)
    requires owns(q,r),c.before==r.state,
        c.start.contains(r.view),valid(c),c.order==orders::win(),
    ensures c.previous==orders::state(r.data.value().is_some()).1,c.previous<2,
{
    c.before.get_timestamp_monotonic(c.start,r.view);
    assert(c.before.hist().contains_timestamp(c.op.load_timestamp));
    assert(c.op.load_timestamp==r.last);
    orders::state_pair(r.data.value().is_some());
}
}
macro_rules! lease_client {
    ($empty:item $full:item $busy:item
    fn exchange_held(&$this:ident,$next:ident:Option<T>)->Result<Option<T>,Option<T>> {
        let ($expected:ident,$after:ident)=$choice:expr;
        let $claim:ident=$a:ident.state.swap(BUSY,Ordering::$win:ident);
        if $seen:ident!=$want:ident {
            if $wrong:ident!=BUSY { $restore:ident.state.store($tag:ident,Ordering::Release); }
            return Err($reject:ident);
        }
        let $prior:ident=unsafe { replace_cell(&$p:ident.data,$value:ident) };
        $release:ident.state.store($state:ident,Ordering::$order:ident);
        Ok($result:ident)
    }) => {
        verus! {
            impl<T> Slot<T> {
                fn execute_held(&$this,$next:Option<T>,Tracked(r):Tracked<&mut Right<T>>,
                    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<Option<T>,Option<T>>)
                    requires owns($this,old(r)),old(vs)@.contains(old(r).view),
                    ensures owns($this,final(r)),final(vs)@.contains(old(vs)@),
                        if old(r).data.value().is_some()!=$next.is_some() {
                            out==Ok(*old(r).data.value()) && *final(r).data.value()==$next
                        } else {
                            out==Err($next) && final(r).data==old(r).data
                        },
                        final(r).last>=old(r).last+2,final(r).view==final(vs)@,
                {
                    let ($expected,$after)=$choice;
                    let tracked rel=ReleaseViewSeen::new();
                    let ($claim,Tracked(acq),Ghost(op))=$a.state.swap(BUSY,
                        Ordering::$win,Tracked(&mut *vs),Tracked(rel),Tracked(&mut r.state));
                    let ghost c=Rmw{before:old(r).state,after:r.state,previous:$claim,next:BUSY,
                        start:old(vs)@,end:vs@,release:rel@,acquire:acq@,op,order:Ordering::$win};
                    proof {
                        orders::state_pair($next.is_some());
                        orders::state_pair(old(r).data.value().is_some());
                        held_tag(old(r),$this,c);
                    }
                    if $seen!=$want {
                        if $wrong!=BUSY {
                            let Ghost(st)=$restore.state.store($tag,Ordering::Release,Tracked(&mut *vs),
                                Tracked(rel),Tracked(&mut r.state));
                            proof {
                                let tag=Publish{before:c.after,after:r.state,start:c.end,end:vs@,release:rel@,
                                    time:st.timestamp,msg:st.message_view,value:$tag};
                                advanced(c,tag,r.last,r.view);
                                r.last=st.timestamp;
                                r.view=vs@;
                            }
                        }
                        return Err($reject);
                    }
                    proof {
                        latest_claim(c,r.last,r.view);
                        exclusive(c,r.last);
                    }
                    let $prior=move_claimed($p,$value,Tracked(&mut r.data),Ghost(c),Ghost(r.view));
                    let Ghost(st)=$release.state.store($state,Ordering::$order,Tracked(&mut *vs),
                        Tracked(rel),Tracked(&mut r.state));
                    proof {
                        let tag=Publish{before:c.after,after:r.state,start:c.end,end:vs@,release:rel@,
                            time:st.timestamp,msg:st.message_view,value:$state};
                        advanced(c,tag,r.last,r.view);
                        r.last=st.timestamp;
                        r.view=vs@;
                    }
                    Ok($result)
                }
            }
        }
    };
}
atomic_slot_steps!(lease_client,leased);
