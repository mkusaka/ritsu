include!("grant.rs");
include!("../src/primitives/reset_steps.rs");
include!("../src/primitives/credit_steps.rs");
include!("../src/permit_steps.rs");

macro_rules! shared {
    ($first:item $second:item $third:item
     fn take_signal($f:ident:&mut usize)->bool $take:block
     fn merge_signal($c:ident:bool,$u:ident:usize)->bool $merge:block) => {
        verus! {
            fn take_signal($f:&mut usize)->(out:bool)
                ensures out==(*old($f)>0), *final($f) + (if out {1int} else {0int}) == *old($f),
            $take
            fn merge_signal($c:bool,$u:usize)->(out:bool)
                ensures out==($c && $u>0),
            $merge
        }
    };
    (fn release_credit($f:ident:usize,$w:ident:bool)->(usize,bool) $body:block) => {
        verus! {
            fn release_credit($f:usize,$w:bool)->(out:(usize,bool))
                requires $f<usize::MAX,
                ensures out.1==$w,out.0==if $w {$f as int} else {$f+1},
            $body
        }
    }
}
reset_steps!(shared);
permit_steps!(shared);

verus! {
spec fn given<W>(q:Map<u128,W>, free:usize, after:Map<u128,W>, current:usize,
                 wake:Option<(u128,W)>, merge:bool) -> bool {
    if merge && free>0 {
        after==q && current==free && wake.is_none()
    } else {
        match wake {
            None => q.is_empty() && after==q && current==free+1,
            Some((id,w)) => current==free && q.contains_key(id) && q[id]==w
                && after==q.remove(id) && forall|k:u128| #[trigger] q.contains_key(k) ==> id<=k,
        }
    }
}
spec fn in_queue<W>(q:Map<u128,W>,ticket:Option<u128>) -> bool {
    ticket.is_some() && q.contains_key(ticket.unwrap())
}
}

macro_rules! checked_credit {
    (fn give<W>($g:ident:&mut BTreeMap<u128,W>, $f:ident:&mut usize, $m:ident:bool)->Option<(u128,W)> $give:block
     fn poll_credit<W>($q:ident:&mut BTreeMap<u128,W>, $n:ident:&mut u128,
          $t:ident:&mut Option<u128>, $u:ident:&mut usize, $w:ident:W)->(bool,Option<W>) $poll:block
     fn cancel_credit<W>($a:ident:&mut BTreeMap<u128,W>, $h:ident:&mut Option<u128>,
          $b:ident:&mut usize, $c:ident:bool)->(Option<W>,Option<(u128,W)>) $cancel:block) => {
        verus! {
            fn give<W>($g:&mut BTreeMap<u128,W>,$f:&mut usize,$m:bool)->(out:Option<(u128,W)>)
                requires *old($f)<usize::MAX, btree_map_wf(old($g)),
                ensures btree_map_wf(final($g)), given(old($g)@,*old($f),final($g)@,*final($f),out,$m),
            $give

            fn poll_credit<W>($q:&mut BTreeMap<u128,W>,$n:&mut u128,$t:&mut Option<u128>,
                $u:&mut usize,$w:W)->(out:(bool,Option<W>))
                requires btree_map_wf(old($q)),fresh(old($q)@,*old($n)), *old($n)<u128::MAX || old($t).is_some() || *old($u)>0,
                ensures btree_map_wf(final($q)),fresh(final($q)@,*final($n)),
                    out.0==final($t).is_none(),
                    if in_queue(old($q)@,*old($t)) {
                        let id=old($t).unwrap();
                        out==(false,Some(old($q)@[id])) && *final($t)==*old($t)
                        && *final($u)==*old($u) && *final($n)==*old($n)
                        && final($q)@==old($q)@.insert(id,$w)
                    } else if old($t).is_none() && *old($u)==0 {
                        out==(false,None::<W>) && *final($t)==Some(*old($n))
                        && *final($u)==0 && *final($n)==*old($n)+1
                        && final($q)@==old($q)@.insert(*old($n),$w)
                    } else {
                        out==(true,Some($w)) && *final($n)==*old($n) && final($q)@==old($q)@
                        && *final($u) + (if old($t).is_none() {1int} else {0int}) == *old($u)
                    },
            $poll

            fn cancel_credit<W>($a:&mut BTreeMap<u128,W>,$h:&mut Option<u128>,
                $b:&mut usize,$c:bool)->(out:(Option<W>,Option<(u128,W)>))
                requires btree_map_wf(old($a)),*old($b)<usize::MAX,
                ensures btree_map_wf(final($a)),final($h).is_none(),
                    if old($h).is_none() {
                        final($a)@==old($a)@ && *final($b)==*old($b) && out==(None::<W>,None::<(u128,W)>)
                    } else if in_queue(old($a)@,*old($h)) {
                        let id=old($h).unwrap();
                        out==(Some(old($a)@[id]),None::<(u128,W)>)
                        && final($a)@==old($a)@.remove(id) && *final($b)==*old($b)
                    } else {
                        out.0.is_none() && given(old($a)@.remove(old($h).unwrap()),*old($b),
                            final($a)@,*final($b),out.1,$c)
                    },
            $cancel
        }
    }
}
credit_steps!(checked_credit);

macro_rules! checked_budget {
    (fn credit_due<W>($q:ident:&BTreeMap<u128,W>, $t:ident:Option<u128>, $f:ident:usize)->bool $body:block) => {
        verus! {
            fn credit_due<W>($q:&BTreeMap<u128,W>, $t:Option<u128>, $f:usize)->(due:bool)
                requires btree_map_wf($q),
                ensures due==if $t.is_some(){!in_queue($q@,$t)}else{$f>0},
            $body
        }
    }
}
credit_budget!(checked_budget);

verus! {
// Every live ticket is either queued or owns a selected credit. Subtract
// queue cardinality from live rights, counting grants from real keys.
spec fn balanced<W>(q:Map<u128,W>, live:Set<u128>, next:u128, free:usize, held:nat, cap:usize)->bool {
    &&& q.dom().subset_of(live)
    &&& forall|id:u128| #[trigger] live.contains(id) ==> id<next
    &&& free>0 ==> q.is_empty()
    &&& free+held+live.len()==cap+q.dom().len()
    &&& selected_prefix(q,live)
}

// Capacity bounds how many older live reservations can remain when
// the recipient obtains its guard. This does not bound callback time.
spec fn admissible(live:Set<u128>,ticket:Option<u128>,held:nat,cap:usize)->bool {
    let earlier=match ticket {Some(id)=>live.filter(|i:u128|i<id),None=>live};
    &&& earlier.len()+held<cap
    &&& cap==1 ==> at_front(live,ticket)
}

proof fn admission_bound<W>(q:Map<u128,W>,live:Set<u128>,ticket:Option<u128>,next:u128,
        free:usize,held:nat,cap:usize)
    requires balanced(q,live,next,free,held,cap),
        match ticket {Some(id)=>live.contains(id) && !q.contains_key(id),None=>free>0},
    ensures admissible(live,ticket,held,cap),
{
    if let Some(id)=ticket {
        let earlier=live.filter(|i:u128|i<id);
        assert(!q.contains_key(id));
        assert(earlier.disjoint(q.dom()));
        assert((earlier+q.dom()).subset_of(live.remove(id)));
        vstd::set_lib::lemma_set_disjoint_lens(earlier,q.dom());
        vstd::set_lib::lemma_len_subset(earlier+q.dom(),live.remove(id));
        if cap==1 {
            assert(earlier.is_empty());
            assert forall|j:u128| #[trigger] live.contains(j) implies id<=j by {
                if j<id {assert(earlier.contains(j));}
            }
        }
    } else {
        assert(q.dom().is_empty());
    }
}

spec fn advance(live:Set<u128>, old:Option<u128>, new:Option<u128>)->Set<u128> {
    let rest=match old {Some(id)=>live.remove(id), None=>live};
    match new {Some(id)=>rest.insert(id), None=>rest}
}

proof fn initial<W>(q:Map<u128,W>, cap:usize)
    requires q==Map::<u128,W>::empty(),
    ensures balanced(q,Set::<u128>::empty(),0,cap,0,cap),
{
    assert(q.dom() =~= Set::<u128>::empty());
}

fn attempt<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,free:&mut usize,
    wake:W,Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,cap:usize)->(out:(bool,Option<W>))
    requires btree_map_wf(old(q)),*old(next)<u128::MAX || old(ticket).is_some() || *old(free)>0,
        balanced(old(q)@,live,*old(next),*old(free),held,cap),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),out.0==final(ticket).is_none(),
        balanced(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),
            *final(free),if out.0 { held+1 } else {held},cap),
        out.0 ==> admissible(live,*old(ticket),held,cap),
        old(ticket).is_none() ==> (out.0==(*old(free)>0)),
        *final(free)+(if old(ticket).is_none() && out.0 {1int}else{0int})==*old(free),
        *final(next)==*old(next)+(if old(ticket).is_none() && !out.0 {1int}else{0int}),
        !out.0 ==> *final(ticket)==if old(ticket).is_some(){*old(ticket)}else{Some(*old(next))},
        out.0 ==> final(q)@==old(q)@ && out.1==Some(wake),
        !out.0 ==> final(q)@==old(q)@.insert(final(ticket).unwrap(),wake)
            && out.1==if old(ticket).is_some() {Some(old(q)@[old(ticket).unwrap()])} else {None},
        old(ticket).is_some() ==> final(q)@.dom()==old(q)@.dom()
            && out.0==!old(q)@.contains_key(old(ticket).unwrap()),
        old(ticket).is_none() ==> final(q)@.dom()==if out.0{
            old(q)@.dom()
        } else {old(q)@.dom().insert(*old(next))},
{
    assert(fresh(q@,*next));
    let prior=*ticket;
    let out=poll_credit(q,next,ticket,free,wake);
    proof {
        if out.0 {admission_bound(old(q)@,live,prior,*old(next),*old(free),held,cap);}
        if in_queue(old(q)@,prior) {
            assert(advance(live,prior,*ticket) =~= live);
            assert(q@.dom() =~= old(q)@.dom());
        } else if ticket.is_some() {
            let id=ticket.unwrap();
            assert(!live.contains(id));
            assert(q@.dom() =~= old(q)@.dom().insert(id));
        }
    }
    out
}

// Match the locked decision after cloning the replacement observer.
// Err returns the unused observer. The same live right remains usable by
// attempt or drop_credit, including a ticket selected before this poll.
fn budgeted_attempt<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    free:&mut usize,wake:W,empty:bool,Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,
    cap:usize)->(out:Result<(bool,Option<W>),W>)
    requires btree_map_wf(old(q)),*old(next)<u128::MAX || old(ticket).is_some() || *old(free)>0,
        balanced(old(q)@,live,*old(next),*old(free),held,cap),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),
        out.is_err()==(empty && if old(ticket).is_some() {
            !in_queue(old(q)@,*old(ticket))
        } else { *old(free)>0 }),
        match out {
            Err(unused) => unused==wake && final(q)@==old(q)@ && *final(ticket)==*old(ticket)
                && *final(next)==*old(next) && *final(free)==*old(free)
                && balanced(final(q)@,live,*final(next),*final(free),held,cap),
            Ok((ready,old_wake)) => (!empty || !ready)
                && balanced(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),
                    *final(free),if ready {held+1} else {held},cap)
                && (ready ==> final(ticket).is_none() && old_wake==Some(wake))
                && (!ready ==> final(ticket).is_some()
                    && final(q)@==old(q)@.insert(final(ticket).unwrap(),wake)),
        },
{
    if empty && credit_due(q,*ticket,*free) { return Err(wake); }
    Ok(attempt(q,next,ticket,free,wake,Ghost(live),Ghost(held),cap))
}

proof fn given_count<W>(before:Map<u128,W>,free:usize,after:Map<u128,W>,
           current:usize,wake:Option<(u128,W)>)
    requires given(before,free,after,current,wake,false),free>0 ==> before.is_empty(),
    ensures after.dom().subset_of(before.dom()),
        current+before.dom().len()==free+after.dom().len()+1,
        current>0 ==> after.is_empty(),
{
    if let Some((id,_))=wake {
        assert(!before.is_empty());
        assert(after.dom() =~= before.dom().remove(id));
    }
}

fn release_owned<W>(q:&mut BTreeMap<u128,W>, free:&mut usize, next:u128, cap:usize,
    Ghost(live):Ghost<Set<u128>>, Ghost(held):Ghost<nat>)->(wake:Option<(u128,W)>)
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,cap),held>0,
    ensures btree_map_wf(final(q)),balanced(final(q)@,live,next,*final(free),(held-1) as nat,cap),
        given(old(q)@,*old(free),final(q)@,*final(free),wake,false),
{
    proof { vstd::set_lib::lemma_len_subset(q@.dom(),live); }
    let wake=give(q,free,false);
    proof { given_count(old(q)@,*old(free),q@,*free,wake); }
    wake
}

fn drop_credit<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,free:&mut usize,next:u128,cap:usize,
    Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>)->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,cap),
        old(ticket).is_some(),live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),final(ticket).is_none(),
        balanced(final(q)@,live.remove(old(ticket).unwrap()),next,*final(free),held,cap),
        out.0.is_some()==old(q)@.contains_key(old(ticket).unwrap()),
        if out.0.is_some() {
            final(q)@==old(q)@.remove(old(ticket).unwrap()) && out.1.is_none()
                && out.0==Some(old(q)@[old(ticket).unwrap()])
        } else {given(old(q)@,*old(free),final(q)@,*final(free),out.1,false)},
{
    let id=ticket.unwrap();
    proof {
        if q@.contains_key(id) { assert(!q@.is_empty()); }
        else {
            assert(q@.dom().subset_of(live.remove(id)));
            vstd::set_lib::lemma_len_subset(q@.dom(),live.remove(id));
        }
    }
    let out=cancel_credit(q,ticket,free,false);
    proof {
        if old(q)@.contains_key(id) {
            assert(q@.dom() =~= old(q)@.dom().remove(id));
        } else {
            assert(old(q)@.remove(id) =~= old(q)@);
            given_count(old(q)@,*old(free),q@,*free,out.1);
        }
    }
    out
}
}

verus! {
fn try_now<W>(free:&mut usize, next:u128,cap:usize,Ghost(q):Ghost<Map<u128,W>>,
    Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>)->(out:bool)
    requires balanced(q,live,next,*old(free),held,cap),
    ensures balanced(q,live,next,*final(free),if out {held+1} else {held},cap),
        out ==> q.is_empty() && admissible(live,None,held,cap),
        out==(*old(free)>0),
{
    proof {if *free>0 {admission_bound(q,live,None,next,*free,held,cap);}}
    take_signal(free)
}

// Coalescing is a different contract. Notify keeps at most one stored
// signal while each selected waiter independently owns its reservation.
spec fn notified<W>(q:Map<u128,W>, free:usize)->bool {
    free<=1 && (free==1 ==> q.is_empty())
}
proof fn one_signal<W>(q:Map<u128,W>,free:usize,after:Map<u128,W>,available:usize,
    wake:Option<(u128,W)>)
    requires notified(q,free),given(q,free,after,available,wake,true),
    ensures notified(after,available), available==1 <==> q.is_empty(),
        wake.is_some() == !q.is_empty(),
{
    if let Some((id,_))=wake { assert(q.contains_key(id)); }
}

fn signal<W>(q:&mut BTreeMap<u128,W>,free:&mut usize)->(wake:Option<(u128,W)>)
    requires btree_map_wf(old(q)),notified(old(q)@,*old(free)),
    ensures btree_map_wf(final(q)),notified(final(q)@,*final(free)),wake.is_some()==!old(q)@.is_empty(),
        given(old(q)@,*old(free),final(q)@,*final(free),wake,true),
{
    let wake=give(q,free,true);
    proof { one_signal(old(q)@,*old(free),q@,*free,wake); }
    wake
}

fn cancel_signal<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,free:&mut usize)
    -> (out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),notified(old(q)@,*old(free)),old(ticket).is_some(),
    ensures btree_map_wf(final(q)),notified(final(q)@,*final(free)),final(ticket).is_none(),
        out.0.is_some() ==> out.1.is_none() && *final(free)==*old(free),
        out.0.is_none() ==> out.1.is_some()==!old(q)@.is_empty(),
        out.0.is_some()==old(q)@.contains_key(old(ticket).unwrap()),
        if out.0.is_some() {
            final(q)@==old(q)@.remove(old(ticket).unwrap()) && out.0==Some(old(q)@[old(ticket).unwrap()])
        } else {given(old(q)@,*old(free),final(q)@,*final(free),out.1,true)},
{
    let id=ticket.unwrap();
    let out=cancel_credit(q,ticket,free,true);
    proof {
        if !old(q)@.contains_key(id) {
            assert(old(q)@.remove(id) =~= old(q)@);
            one_signal(old(q)@,*old(free),q@,*free,out.1);
        }
    }
    out
}
}
