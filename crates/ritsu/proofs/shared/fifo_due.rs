use std::collections::BTreeSet;
#[path = "../../src/channel/fair/reservation.rs"]
mod reservation;

verus! {
// Projection of range(..id).count(): vstd supports ordered iteration but
// not the range adapter. No rank or reservation count comes from the caller.
fn older(due:&BTreeSet<u128>,id:u128)->(n:usize)
    requires btree_set_wf(due),
    ensures n==rank::ahead(due@,id).len(),
{
    let bound=due.len();
    let mut it=due.iter();
    let ghost keys=it.remaining();
    let mut n=0usize;
    proof {
        assert(key_obeys_cmp_spec::<u128>());
        assert(increasing_seq(keys));
        assert forall|i:int,j:int| 0<=i<j<keys.len() implies *#[trigger] keys[i]<*#[trigger] keys[j] by {
            assert(<&u128 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(&keys[i],&keys[j]) is Less);
            assert(<u128 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(keys[i],keys[j]) is Less);
        }
        assert(keys.unref().no_duplicates());
        keys.unref().unique_seq_to_set();
    }
    loop
        invariant keys.unref().to_set()==due@,keys.len()==bound,n<=bound,
            it.remaining()==keys.skip(n as int),
            forall|i:int,j:int| 0<=i<j<keys.len() ==> *#[trigger] keys[i]<*#[trigger] keys[j],
            forall|i:int| 0<=i<n ==> *#[trigger] keys[i]<id,
        decreases bound-n,
    {
        match it.next() {
            Some(k) if *k<id=>{
                assert(it.remaining() =~= keys.skip(n+1));
                n+=1;
            },
            _=>{
                proof {
                    let prefix=keys.unref().take(n as int);
                    assert(prefix.len()==n);
                    assert(prefix.no_duplicates());
                    prefix.unique_seq_to_set();
                    assert forall|k:u128| #[trigger] rank::ahead(due@,id).contains(k) implies prefix.contains(k) by {
                        assert(keys.unref().contains(k));
                        let j=choose|j:int| 0<=j<keys.len() && keys.unref()[j]==k;
                        assert(*keys[j]==k);
                        if j>n {assert(*keys[n as int]<*keys[j]);}
                        assert(prefix[j]==k);
                    }
                    assert forall|k:u128| #[trigger] prefix.contains(k) implies rank::ahead(due@,id).contains(k) by {
                        let j=choose|j:int| 0<=j<prefix.len() && prefix[j]==k;
                        assert(*keys[j]==k);
                        assert(keys.unref().contains(k));
                    }
                    assert(prefix.to_set() =~= rank::ahead(due@,id));
                    assert(prefix.to_set().len()==n);
                }
                return n;
            },
        }
    }
}

spec fn ranked<W>(q:Map<u128,W>,live:Set<u128>,n:nat)->bool {
    rank::covers(q.dom(),live.difference(q.dom()),n)
}

// After a grant, cancellation or increase in supply, a minimum removal
// adds one earlier selection for each remaining waiter.
proof fn rerank<W>(q:Map<u128,W>,after:Map<u128,W>,live:Set<u128>,ticket:Option<u128>,
    wake:Option<(u128,W)>,n:nat,m:nat)
    requires ranked(q,live,n),q.dom().subset_of(live),
        if queued(q,ticket) {after==q.remove(ticket.unwrap()) && wake.is_none() && m==n}
        else {removal(q,after,wake) && (q.is_empty() || m==0 ||
            m+(if ticket.is_some(){1int}else{0int})<=n+(if wake.is_some(){1int}else{0int}))},
    ensures ranked(after,remove_ticket(live,ticket),m),
{
    let selected=live.difference(q.dom());
    let rest=remove_ticket(live,ticket).difference(after.dom());
    if queued(q,ticket) {
        assert(rest =~= selected);
        assert forall|k:u128| #[trigger] after.dom().contains(k) implies m<=rank::ahead(rest,k).len() by {
            assert(q.dom().contains(k));
        }
    } else if !q.is_empty() && m>0 {
        let base=if wake.is_some(){(m-1) as nat}else{m};
        let left=remove_ticket(selected,ticket);
        if let Some(id)=ticket {rank::debit(q.dom(),selected,id,n,base);}
        else {
            assert forall|k:u128| #[trigger] q.dom().contains(k) implies base<=rank::ahead(left,k).len() by {}
        }
        if let Some((k,_))=wake {
            assert forall|j:u128| #[trigger] q.dom().contains(j) implies k<=j by {assert(q.contains_key(j));}
            rank::credit(q.dom(),left,k,base);
            assert(rest =~= left.insert(k));
            assert(after.dom() =~= q.dom().remove(k));
        } else {assert(rest =~= left);}
    } else if q.is_empty() {assert(after.dom() =~= Set::empty());}
}

spec fn entitled(due:Set<u128>,t:Option<u128>,units:int,closed:bool)->bool {
    closed || units>match t {Some(id)=>rank::ahead(due,id).len(),None=>due.len()}
}

spec fn due_after<W>(q:Map<u128,W>,due:Set<u128>,prior:Option<u128>,done:bool)->Set<u128> {
    if done {remove_ticket(due,prior)} else if queued(q,prior) {due} else {add_ticket(due,prior)}
}

// Either hand a ready turn to the ordinary payload cut or finish the
// entire pending cut here, including the selected loser's old-key restore.
fn prepare<W>(q:&mut BTreeMap<u128,W>,due:&mut BTreeSet<u128>,next:&mut u128,
    t:&mut Option<u128>,wake:W,used:usize,limit:usize,closed:bool,writer:bool,Ghost(live):Ghost<Set<u128>>)
    ->(out:(bool,Option<W>))
    requires btree_map_wf(old(q)),btree_set_wf(old(due)),old(due)@.subset_of(live),
        covers(old(q)@,live,*old(next),used as int,limit,closed,writer),
        ranked(old(q)@,live,rank::demand(writer,if writer {(limit-used) as nat}else{used as nat})),
        old(t).is_some() ==> live.contains(old(t).unwrap()),
        old(t).is_some() || *old(next)<u128::MAX || entitled(old(due)@,*old(t),if writer {limit-used}else{used as int},closed),
    ensures btree_map_wf(final(q)),btree_set_wf(final(due)),
        out.0==(!queued(old(q)@,*old(t)) && entitled(old(due)@,*old(t),if writer {limit-used}else{used as int},closed)),
        final(due)@==due_after(old(q)@,old(due)@,*old(t),out.0),
        old(t).is_some() ==> *final(next)==*old(next),
        if out.0 {final(q)@==old(q)@ && *final(t)==*old(t) && *final(next)==*old(next) && out.1==Some(wake)}
        else {
            let now=revised(live,*old(t),*final(t));
            &&& queued(final(q)@,*final(t))
            &&& *final(t)==if old(t).is_some(){*old(t)}else{Some(*old(next))}
            &&& watch_change(old(q)@,final(q)@,*final(t),Some(wake),out.1,None)
            &&& covers(final(q)@,now,*final(next),used as int,limit,closed,writer)
            &&& ranked(final(q)@,now,rank::demand(writer,if writer {(limit-used) as nat}else{used as nat}))
        },
{
    let units=if writer {limit-used}else{used};
    let ghost waiting=q@.dom();
    let ghost selected=live.difference(waiting);
    let ghost n=rank::demand(writer,units as nat);
    let prior=*t;
    assert(fresh(q@,*next));
    assert(waiting.union(selected) =~= live);
    if let Some(id)=prior {
        if q.contains_key(&id) {
            let result=poll_retry(q,next,t,wake,false);
            assert(q@.dom() =~= waiting);
            assert(revised(live,prior,*t) =~= live);
            return result;
        }
        if closed || reservation::admits(units,older(due,id)) {
            reservation::release(due,id);
            return (true,Some(wake));
        }
        let ghost before=due@;
        reservation::mark(due,id);
        let _=rank::covered_retry(q,id,wake,units,Ghost(before),Ghost(selected),Ghost(writer));
        assert(revised(live,prior,*t) =~= live);
        assert(live.difference(q@.dom()) =~= selected.remove(id));
    } else {
        if closed || reservation::unreserved(units,due.len())>0 {return (true,Some(wake));}
        let id=*next;
        let result=poll_retry(q,next,t,wake,false);
        assert(!result.0 && result.1.is_none());
        proof {
            assert(rank::ahead(due@,id) =~= due@);
            rank::join_waiting(waiting,selected,due@,id,n);
            assert(q@.dom() =~= waiting.insert(id));
            assert(live.insert(id).difference(q@.dom()) =~= selected);
        }
    }
    proof {
        let now=revised(live,prior,*t);
        let left=now.difference(q@.dom());
        let id=t.unwrap();
        assert(ranked(q@,now,n));
        assert(q@.dom().contains(id));
        assert(n<=rank::ahead(left,id).len());
        assert(rank::ahead(left,id).subset_of(left));
        vstd::set_lib::lemma_len_subset(rank::ahead(left,id),left);
    }
    (false,None)
}
}
