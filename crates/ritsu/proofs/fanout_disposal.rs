// The channel gives up one reference per released slot. A caller may
// still hold another reference to any of the same payloads.
include!("fanout.rs");
include!("support/failure.rs");
include!("shared/visits.rs");

verus! {
// Only a cursor at the first boundary can open a new releasable
// prefix. Leaving a later boundary cannot change the nonzero head.
fn retire_slowest<T,F,R:Fn(T)->Outcome<F>,D:Fn(F)>(
    history:&mut VecDeque<(T,usize)>,first:&mut usize,
    revision:u64,seen:u64,run:R,dispose:D)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires old(history)@.len()<=revision,old(history)@.len()<=usize::MAX,seen<=revision,
        bucket(revision,old(history)@.len() as usize,seen)==0,*old(first)>0,
        forall|v:T| #[trigger] run.requires((v,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures first_failure(out.1@,out.0),disposed(dispose,out.1@),
        final(history)@.len()+out.1@.len()==old(history)@.len(),
        final(history)@==old(history)@.skip(out.1@.len() as int),
        *final(first)==boundary(old(history)@,(*old(first)-1) as usize,out.1@.len() as int),
        *final(first)>0 || final(history)@.len()==0,
        forall|i:int| #![trigger boundary(old(history)@,(*old(first)-1) as usize,i)]
            0<=i<out.1@.len() ==> boundary(old(history)@,(*old(first)-1) as usize,i)==0,
        forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==>
            run.ensures((old(history)@[i].0,),out.1@[i]),
{
    let index=frontier(revision,history.len(),seen);
    assert(index==0);
    leave(first);
    let retired=release_prefix(history,first);
    let ghost items=retired@;
    let (saved,log)=visit_all(retired,run,dispose);
    proof {
        earliest(log@);
        assert forall|i:int| #![trigger boundary(old(history)@,(*old(first)-1) as usize,i)]
            0<=i<log@.len() implies boundary(old(history)@,(*old(first)-1) as usize,i)==0 by {
            assert(items[i]==old(history)@[i].0);
        }
        assert forall|i:int| #![trigger log@[i]] 0<=i<log@.len() implies
            run.ensures((old(history)@[i].0,),log@[i]) by {
            assert(items[i]==old(history)@[i].0);
            assert(run.ensures((items[i],),log@[i]));
        }
    }
    (saved,log)
}

// Project VecDeque::into_iter by front removal. The tuple includes
// the boundary count; it is never interpreted as a retained reference.
fn consume_detached<T>(initial:VecDeque<T>)->(out:Vec<T>)
    ensures out@==initial@,
{
    let ghost all=initial@;
    let mut q=initial;
    let mut items=Vec::new();
    while q.len()>0
        invariant items@+q@==all,
        decreases q@.len(),
    {
        let head=q.pop_front().unwrap();
        items.push(head);
        assert(items@+q@ =~= all);
    }
    assert(items@ =~= all);
    items
}

fn retire_final<T,F,R:Fn((T,usize))->Outcome<F>,D:Fn(F)>(
    history:&mut VecDeque<(T,usize)>,first:&mut usize,run:R,dispose:D)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires forall|v:(T,usize)| #[trigger] run.requires((v,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures final(history)@.len()==0,*final(first)==0,
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        out.1@.len()==old(history)@.len(),traversed(run,old(history)@,out.1@),
{
    *first=0;
    let mut detached=VecDeque::new();
    std::mem::swap(history,&mut detached);
    let items=consume_detached(detached);
    let (saved,log)=visit_all(items,run,dispose);
    proof {earliest(log@);}
    (saved,log)
}
}

verus! {
spec fn inventory<T>(r:u64,h:Seq<(T,usize)>,first:usize,peers:Seq<u64>)->bool {
    &&& h.len()<=r && h.len()<=usize::MAX
    &&& valid_cursors(r,peers)
    &&& forall|i:int| #![trigger boundary(h,first,i)] 0<=i<=h.len() ==>
        boundary(h,first,i)==readers_at(r,h.len() as usize,peers,i)
}

// Rebase all cursor counts after an arbitrary-length release. A
// positive release cannot generate lag for any surviving receiver.
proof fn shift_prefix(r:u64,n:usize,c:Seq<u64>,cut:nat,i:int)
    requires n<=r,valid_cursors(r,c),cut<=n,0<=i,
        forall|j:int| #![trigger readers_at(r,n,c,j)] 0<=j<cut ==> readers_at(r,n,c,j)==0,
    ensures readers_at(r,(n-cut) as usize,c,i)==readers_at(r,n,c,i+cut),
        cut>0 ==> forall|j:int| 0<=j<c.len() ==> #[trigger] c[j]>=r-(n-cut),
    decreases cut,
{
    if cut>0 {
        let previous=(cut-1) as nat;
        shift_prefix(r,n,c,previous,0);
        shift_prefix(r,n,c,previous,i+1);
        assert(readers_at(r,n,c,previous as int)==0);
        retire_counts(r,(n-previous) as usize,c,i);
    }
}

proof fn leave_front<T>(r:u64,h:Seq<(T,usize)>,first:usize,c:Seq<u64>,seen:u64)
    requires h.len()<=r,h.len()<=usize::MAX,seen<=r,valid_cursors(r,c),bucket(r,h.len() as usize,seen)==0,
        inventory(r,h,first,c.push(seen)),
    ensures first>0,inventory(r,h,(first-1) as usize,c),
{
    let n=h.len() as usize;
    add_cursor(r,n,c,seen,0);
    assert(boundary(h,first,0)==readers_at(r,n,c.push(seen),0));
    assert(first>0);
    assert forall|i:int| #![trigger boundary(h,(first-1) as usize,i)] 0<=i<=h.len() implies
        boundary(h,(first-1) as usize,i)==readers_at(r,n,c,i) by {
        add_cursor(r,n,c,seen,i);
        assert(boundary(h,first,i)==readers_at(r,n,c.push(seen),i));
    }
}

proof fn rebase<T>(r:u64,h:Seq<(T,usize)>,first:usize,c:Seq<u64>,cut:nat)
    requires inventory(r,h,first,c),cut<=h.len(),
        forall|i:int| #![trigger boundary(h,first,i)] 0<=i<cut ==> boundary(h,first,i)==0,
    ensures inventory(r,h.skip(cut as int),boundary(h,first,cut as int),c),
        cut>0 ==> forall|j:int| 0<=j<c.len() ==> #[trigger] c[j]>=r-(h.len()-cut),
{
    let n=h.len() as usize;
    let suffix=h.skip(cut as int);
    let after=boundary(h,first,cut as int);
    assert forall|i:int| #![trigger readers_at(r,n,c,i)] 0<=i<cut implies
        readers_at(r,n,c,i)==0 by {assert(boundary(h,first,i)==0);}
    shift_prefix(r,n,c,cut,0);
    assert forall|i:int| #![trigger boundary(suffix,after,i)] 0<=i<=suffix.len() implies
        boundary(suffix,after,i)==readers_at(r,suffix.len() as usize,c,i) by {
        shift_prefix(r,n,c,cut,i);
        assert(boundary(h,first,i+cut)==readers_at(r,n,c,i+cut));
        if i>0 {assert(suffix[i-1]==h[i+cut-1]);}
    }
}
}

verus! {
// Couple retirement outcomes to the actual subscriber counts. Peers
// need not move their cursors, even if the entire history is released.
fn depart_front<T,F,R:Fn(T)->Outcome<F>,D:Fn(F)>(
    history:&mut VecDeque<(T,usize)>,first:&mut usize,
    revision:u64,seen:u64,Ghost(peers):Ghost<Seq<u64>>,run:R,dispose:D)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires peers.len()>0,valid_cursors(revision,peers),seen<=revision,
        inventory(revision,old(history)@,*old(first),peers.push(seen)),
        bucket(revision,old(history)@.len() as usize,seen)==0,
        forall|v:T| #[trigger] run.requires((v,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures inventory(revision,final(history)@,*final(first),peers),
        final(history)@==old(history)@.skip(out.1@.len() as int),
        final(history)@.len()+out.1@.len()==old(history)@.len(),
        *final(first)>0 || final(history)@.len()==0,
        out.1@.len()>0 ==> forall|j:int| 0<=j<peers.len() ==>
            #[trigger] peers[j]>=revision-final(history)@.len(),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==>
            run.ensures((old(history)@[i].0,),out.1@[i]),
{
    let ghost h=history@;
    let ghost count=*first;
    proof {leave_front(revision,h,count,peers,seen);}
    let (saved,log)=retire_slowest(history,first,revision,seen,run,dispose);
    proof {
        let left=(count-1) as usize;
        rebase(revision,h,left,peers,log@.len());
    }
    (saved,log)
}
}

verus! {
// Establish the cursor invariant for subsequent departures on the
// actual append result, including eviction from a full deque.
fn publish_history<T>(history:&mut VecDeque<(T,usize)>,first:&mut usize,limit:usize,
    revision:&mut u64,closed:&mut bool,receivers:usize,value:T,Ghost(peers):Ghost<Seq<u64>>)
    ->(out:Result<Option<(T,usize)>,T>)
    requires inventory(*old(revision),old(history)@,*old(first),peers),
        peers.len()==receivers,0<limit,old(history)@.len()<=limit,
        *old(revision)==u64::MAX ==> *old(closed),
    ensures inventory(*final(revision),final(history)@,*final(first),peers),
        final(history)@.len()<=limit,*final(revision)==u64::MAX ==> *final(closed),
        out.is_ok()==(!*old(closed) && receivers>0),
        if out.is_err() {
            &&& out==Err::<Option<(T,usize)>,T>(value)
            &&& *final(revision)==*old(revision) && *final(closed)==*old(closed)
            &&& final(history)@==old(history)@ && *final(first)==*old(first)
        } else {
            &&& *final(revision)==*old(revision)+1
            &&& if old(history)@.len()==limit {
                out==Ok::<Option<(T,usize)>,T>(Some(old(history)@[0]))
                && final(history)@==old(history)@.skip(1).push((value,0usize))
            } else {
                out==Ok::<Option<(T,usize)>,T>(None) && final(history)@==old(history)@.push((value,0usize))
            }
        },
{
    let (next,sealed,ok)=advance(*revision,*closed);
    if !ok || receivers==0 {return Err(value);}
    let n=history.len();
    let ghost before=history@;
    let ghost r=*revision;
    let ghost entry=(value,0usize);
    let evicted=append(history,limit,(value,0usize));
    assert(boundary(before,*old(first),0)==readers_at(r,n,peers,0));
    if let Some((_,waiting))=&evicted {
        assert(boundary(before,*old(first),1)==readers_at(r,n,peers,1));
        fold_evicted(first,*waiting,*revision,n,Ghost(peers));
    }
    *revision=next;
    *closed=sealed;
    proof {
        assert(valid_cursors(next,peers));
        if n==limit {assert(history@ =~= before.skip(1).push(entry));}
        assert forall|i:int| #![trigger boundary(history@,*first,i)] 0<=i<=history@.len() implies
            boundary(history@,*first,i)==readers_at(next,history@.len() as usize,peers,i) by {
            publish_counts(r,n,limit,peers,i);
            if i>0 {
                let old_index=if n==limit {i+1} else {i};
                if old_index>n {
                    reader_bounds(r,n,peers,old_index);
                    assert(history@[i-1]==entry);
                } else {
                    assert(history@[i-1]==before[old_index-1]);
                    assert(boundary(before,*old(first),old_index)==readers_at(r,n,peers,old_index));
                }
            }
        }
    }
    Ok(evicted)
}
}

verus! {
// The only reader at the oldest boundary takes the channel's reference.
// Project the in-place update of history[0].1 as a pop/update/push
// inside the mutex. No other reservation or slot changes in that cut.
fn transfer_oldest<T>(history:&mut VecDeque<(T,usize)>,first:&mut usize,revision:u64,
    seen:&mut u64,closed:bool,Ghost(peers):Ghost<Seq<u64>>)->(out:T)
    requires inventory(revision,old(history)@,*old(first),peers.push(*old(seen))),
        *old(first)==1,old(history)@.len()>0,*old(seen)==revision-old(history)@.len(),
        valid_cursors(revision,peers),peers.len()<usize::MAX,
    ensures inventory(revision,final(history)@,*final(first),peers.push(*final(seen))),
        *final(seen)==*old(seen)+1,final(history)@==old(history)@.skip(1),
        out==old(history)@[0].0,*final(first)==old(history)@[0].1+1,
{
    let n=history.len();
    let ghost h=history@;
    let ghost pos=*seen;
    let position=locate(revision,n,closed,seen);
    assert(position==Position::Index(0usize));
    leave(first);
    let (value,mut after)=history.pop_front().unwrap();
    proof {
        add_cursor(revision,n,peers,pos,1);
        reader_bounds(revision,n,peers,1);
        assert(boundary(h,1usize,1)==readers_at(revision,n,peers.push(pos),1));
        assert(after==readers_at(revision,n,peers,1));
    }
    add_readers(&mut after,1);
    history.push_front((value,after));
    let ghost shifted=history@;
    let ghost cursors=peers.push(*seen);
    proof {
        assert(shifted.skip(1) =~= h.skip(1));
        assert(valid_cursors(revision,cursors));
        assert forall|i:int| #![trigger boundary(shifted,0usize,i)] 0<=i<=shifted.len() implies
            boundary(shifted,0usize,i)==readers_at(revision,n,cursors,i) by {
            add_cursor(revision,n,peers,pos,i);
            add_cursor(revision,n,peers,*seen,i);
            assert(boundary(h,1usize,i)==readers_at(revision,n,peers.push(pos),i));
            if i>1 {assert(shifted[i-1]==h[i-1]);}
        }
        assert(inventory(revision,shifted,0usize,cursors));
        rebase(revision,shifted,0usize,cursors,1);
    }
    let released=release_front(history,first).unwrap();
    assert(history@ =~= shifted.skip(1));
    released
}
}
