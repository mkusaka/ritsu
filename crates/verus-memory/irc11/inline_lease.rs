// A private queue lease carries the last tag view. The unconditional
// RMW returns the observed byte, so there is no failed-CAS premise.
include!("inline_board.rs");
include!("../proofs/support/busy_swap.rs");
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

// A stale view can observe BUSY inside an earlier timestamp gap. The
// unconditional swap only inserts a second BUSY into that gap. Neither
// the current tag nor the right to the payload changes.
proof fn stale_swap<T>(r:&Right<T>,q:&Slot<T>,c:Rmw<u8>)
    requires owns(q,r),c.before==r.state,valid(c),c.order==orders::win(),c.next==2,
    ensures c.previous!=2 ==> c.previous==orders::state(r.data.value().is_some()).1,
        c.previous==2 ==> {
            &&& c.after.hist().is_max_timestamp(r.last)
            &&& c.after.hist().get(r.last)==r.state.hist().get(r.last)
            &&& guarded(c.after,r.last)
            &&& c.after.get_timestamp(r.view)==r.state.get_timestamp(r.view)
            &&& c.end.contains(c.start)
        },
{
    let t=c.op.load_timestamp;
    assert(c.before.hist().contains_timestamp(t));
    assert(c.before.hist().get(t)==Some((c.previous,c.op.load_message_view)));
    assert(!c.before.hist().contains_timestamp(t+1));
    orders::state_pair(r.data.value().is_some());
    if c.previous!=2 {
        assert(t==r.last);
        return;
    }
    assert(t+1<r.last);
    assert(c.after.hist().contains_timestamp(r.last));
    assert forall|i:nat| #[trigger] c.after.hist().contains_timestamp(i) implies i<=r.last by {
        if i!=t+1 {assert(c.before.hist().contains_timestamp(i));}
    }
    assert forall|i:nat| i<r.last && (#[trigger] c.after.hist().get(i)).is_some()
        && c.after.hist().get(i).unwrap().0!=2 implies c.after.hist().contains_timestamp(i+1) by {
        assert(i!=t+1);
        assert(c.before.hist().get(i)==c.after.hist().get(i));
        assert(c.before.hist().contains_timestamp(i+1));
    }
    c.after.get_timestamp_loc(c.before,r.view);
    ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
    ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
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
                // Only the tag permission visits the competing calls.
                // They cannot obtain or even inspect the payload.
                fn overlap(&$this,n:usize,Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,
                    Ghost(start):Ghost<nat>)->(end:Ghost<nat>)
                    requires old(p).loc()==$this.state.loc(),blocked(*old(p),start,start),
                    ensures final(p).loc()==$this.state.loc(),blocked(*final(p),start,end@),
                {
                    let ghost mut tip=start;
                    let mut i=0usize;
                    while i<n
                        invariant i<=n,p.loc()==$this.state.loc(),blocked(*p,start,tip),
                        decreases n-i,
                    {
                        let tracked mut peer=ViewSeen::new();
                        let tracked rel=ReleaseViewSeen::new();
                        let ghost before=*p;
                        let ghost view=peer@;
                        let (observed,Tracked(acq),Ghost(op))=$a.state.swap(BUSY,Ordering::$win,
                            Tracked(&mut peer),Tracked(rel),Tracked(&mut *p));
                        proof {
                            let other=Rmw{before,after:*p,previous:observed,next:BUSY,
                                start:view,end:peer@,release:rel@,acquire:acq@,op,order:Ordering::$win};
                            tip=block_step(other,start,tip);
                        }
                        assert(observed==BUSY);
                        i+=1;
                    }
                    Ghost(tip)
                }

                fn execute_held(&$this,$next:Option<T>,rivals:usize,Tracked(r):Tracked<&mut Right<T>>,
                    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<Option<T>,Option<T>>)
                    requires owns($this,old(r)),
                    ensures owns($this,final(r)),final(vs)@.contains(old(vs)@),
                        if final(r).last==old(r).last {
                            !old(vs)@.contains(old(r).view) && final(r).view==old(r).view
                                && out==Err($next) && final(r).data==old(r).data
                        } else {
                            final(r).last>=old(r).last+2 && final(r).view==final(vs)@ &&
                            if old(r).data.value().is_some()!=$next.is_some() {
                                out==Ok(*old(r).data.value()) && *final(r).data.value()==$next
                            } else {
                                out==Err($next) && final(r).data==old(r).data
                            }
                        },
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
                        stale_swap(old(r),$this,c);
                        if c.start.contains(old(r).view) { held_tag(old(r),$this,c); }
                    }
                    if $seen!=$want {
                        if $wrong!=BUSY {
                            proof {
                                latest_claim(c,r.last,r.view);
                                block_start(c,r.last);
                            }
                            let Ghost(tip)=$this.overlap(rivals,Tracked(&mut r.state),Ghost(r.last+1));
                            let ghost busy=r.state;
                            let Ghost(st)=$restore.state.store($tag,Ordering::Release,Tracked(&mut *vs),
                                Tracked(rel),Tracked(&mut r.state));
                            proof {
                                let tag=Publish{before:busy,after:r.state,start:c.end,end:vs@,release:rel@,
                                    time:st.timestamp,msg:st.message_view,value:$tag};
                                block_end(c,tag,r.last,tip,r.view);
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
                    proof {block_start(c,r.last);}
                    let Ghost(tip)=$this.overlap(rivals,Tracked(&mut r.state),Ghost(r.last+1));
                    let ghost busy=r.state;
                    let Ghost(st)=$release.state.store($state,Ordering::$order,Tracked(&mut *vs),
                        Tracked(rel),Tracked(&mut r.state));
                    proof {
                        let tag=Publish{before:busy,after:r.state,start:c.end,end:vs@,release:rel@,
                            time:st.timestamp,msg:st.message_view,value:$state};
                        block_end(c,tag,r.last,tip,r.view);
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
