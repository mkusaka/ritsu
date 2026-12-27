// Open bounded queue from first registration. Count live keys up to
// the target and follow the selection phase of the oldest live ticket.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
mod progress { include!("role_progress.rs"); }


// Reuse the full registration body and its checked contract. The
// wrapper exposes just the two paths that do not own a selected turn.
mod registrations {
    include!("../../ritsu/proofs/subscription.rs");
    verus! {
    pub(super) fn pending<W>(waiting:&mut BTreeMap<u128,W>,next:&mut u128,
        ticket:&mut Option<u128>,wake:W,ready:bool)->(out:Option<W>)
        requires btree_map_wf(old(waiting)),
            forall|k:u128| #[trigger] old(waiting)@.contains_key(k) ==> k<*old(next),
            if old(ticket).is_some() {old(waiting)@.contains_key(old(ticket).unwrap())}
            else {!ready && *old(next)<u128::MAX},
        ensures btree_map_wf(final(waiting)),
            forall|k:u128| #[trigger] final(waiting)@.contains_key(k) ==> k<*final(next),
            if old(ticket).is_some() {
                let id=old(ticket).unwrap();
                &&& *final(ticket)==*old(ticket) && *final(next)==*old(next)
                &&& out==Some(old(waiting)@[id])
                &&& final(waiting)@==old(waiting)@.insert(id,wake)
            } else {
                &&& *final(ticket)==Some(*old(next)) && *final(next)==*old(next)+1
                &&& out.is_none()
                &&& final(waiting)@==old(waiting)@.insert(*old(next),wake)
            },
    {
        let (grant,retired)=poll_retry(waiting,next,ticket,wake,ready);
        assert(!grant);
        retired
    }
    }
}

// Expand the root wait macros after the nested registration client.
include!("../../ritsu/proofs/fair_channel.rs");

verus! {
struct Prefix {
    target:u128,
    writer:bool,
    live:Set<u128>,
    overdue:Set<u128>,
    selected:Set<u128>,
    available:usize,
    head:u128,
}
enum Event { Supply, Poll(u128), Cancel(u128), Later, Other }
struct Turn { q:Prefix,last:Event }
enum Role { Supply, Owner(u128), Done }

spec fn valid(q:Prefix)->bool {
    &&& q.overdue.subset_of(q.live)
    &&& q.selected.subset_of(q.live)
    &&& q.live.contains(q.target) ==> {
        &&& q.live.contains(q.head)
        &&& forall|k:u128| #[trigger] q.live.contains(k) ==> q.head<=k<=q.target
        &&& covers(q.live.difference(q.selected),q.selected,demand(q.writer,q.available as nat))
    }
}

spec fn step(s:Prefix,t:Prefix,input:Event)->bool {
    &&& valid(s) && valid(t)
    &&& s.target==t.target && s.writer==t.writer
    // Surviving reservations persist. Selection can be consumed only by
    // that owner's poll or cancellation, including while quota defers it.
    &&& s.live.contains(s.target) && s.live==t.live ==> {
        &&& s.overdue.contains(s.head) ==> t.overdue.contains(s.head)
        &&& s.selected.contains(s.head) && input!=Event::Poll(s.head)
            ==> cfg!(forget_selection) || t.selected.contains(s.head)
    }
    &&& if !s.live.contains(s.target) {
        !t.live.contains(t.target)
    } else {
        match input {
            Event::Supply=>t.live==s.live && t.available>s.available,
            Event::Poll(k)=>s.selected.contains(k) && (
                if s.available>ahead(s.overdue,k).len() {
                    t.live==s.live.remove(k) && t.available+1==s.available
                } else {
                    &&& t.live==s.live && t.available==s.available
                    &&& cfg!(skip_reservation) || t.overdue.contains(k)
                }
            ),
            Event::Cancel(k)=>s.live.contains(k) && t.live==s.live.remove(k)
                && t.available==s.available,
            Event::Later=>t.live==s.live && t.available+1==s.available
                && (cfg!(steal_overdue) || s.available>s.overdue.len()),
            Event::Other=>t.live==s.live && t.available==s.available,
        }
    }
}

// Truncation at the target preserves coverage because every observer
// ahead of a retained key is also in the prefix. No bound on younger
// registrations enters the claim.
spec fn through(keys:Set<u128>,target:u128)->Set<u128> {
    keys.filter(|id:u128|id<=target)
}

proof fn covered_prefix(waiting:Set<u128>,selected:Set<u128>,target:u128,n:nat)
    requires covers(waiting,selected,n),
    ensures ({
        let live=through(waiting.union(selected),target);
        let chosen=through(selected,target);
        covers(live.difference(chosen),chosen,n)
    }),
{
    let live=through(waiting.union(selected),target);
    let chosen=through(selected,target);
    assert forall|k:u128| #[trigger] live.difference(chosen).contains(k)
        implies n<=ahead(chosen,k).len() by {
        assert(live.contains(k));
        assert(k<=target);
        assert(!selected.contains(k));
        assert(waiting.contains(k));
        assert(ahead(chosen,k) =~= ahead(selected,k));
        assert(n<=ahead(selected,k).len());
    }
}

// A single committed item or released slot changes the shared coverage
// counts. Pass through the runtime supply decision even when an existing
// writer already owns the retry and no callback moves.
fn physical_supply<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(Option<(u128,W)>,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        writer==q.writer,used<=limit,
        if writer {used>0 && q.available==limit-used} else {used<limit && q.available==used},
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),
    ensures btree_map_wf(final(waiting)),step(q,out.1@,Event::Supply),
        out.1@.available==q.available+1,out.1@.overdue==q.overdue,
        ({
            let next=match out.0 {None=>selected,Some((id,_))=>selected.insert(id)};
            &&& out.1@.selected==through(next,q.target)
            &&& out.1@.live==through(final(waiting)@.dom().union(next),q.target)
            &&& q.selected.subset_of(out.1@.selected)
            &&& out.0.is_some() ==> old(waiting)@.contains_key(out.0.unwrap().0)
                && out.0.unwrap().1==old(waiting)@[out.0.unwrap().0]
        }),
{
    let wake=supply(waiting,writer,used,limit,Ghost(selected));
    let ghost next=match wake {None=>selected,Some((id,_))=>selected.insert(id)};
    let ghost t=Prefix{available:(q.available+1) as usize,selected:through(next,q.target),..q};
    proof {
        let keys=old(waiting)@.dom();
        if let Some((id,_))=wake {
            assert(keys.contains(id));
            assert(waiting@.dom() =~= keys.remove(id));
        }
        assert(waiting@.dom().union(next) =~= keys.union(selected));
        assert(t.available==q.available+1);
        assert(covers(waiting@.dom(),next,demand(writer,t.available as nat)));
        covered_prefix(waiting@.dom(),next,q.target,demand(writer,t.available as nat));
        assert(q.selected.subset_of(t.selected));
        assert(t.selected.subset_of(t.live));
        assert(valid(t));
    }
    (wake,Ghost(t))
}

// Batch and single-item receives use the same writer selection. After
// either operation there is space and exactly one turn is sufficient,
// regardless of how many slots were released.
fn physical_writer_batch<W>(waiting:&mut BTreeMap<u128,W>,used:usize,limit:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(Option<(u128,W)>,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),q.writer,
        0<used<=limit,q.available==limit-used,
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(true,used,limit)),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),
    ensures btree_map_wf(final(waiting)),step(q,out.1@,Event::Supply),
        out.1@.available==limit,out.1@.overdue==q.overdue,
        ({
            let next=match out.0 {None=>selected,Some((id,_))=>selected.insert(id)};
            &&& out.1@.selected==through(next,q.target)
            &&& out.1@.live==through(final(waiting)@.dom().union(next),q.target)
        }),
{
    let (wake,after)=physical_supply(waiting,true,used,limit,Ghost(q),Ghost(selected));
    let ghost one=after@;
    let ghost t=Prefix{available:limit,..one};
    assert(demand(true,one.available as nat)==demand(true,limit as nat));
    assert(valid(t));
    (wake,Ghost(t))
}

// Recompute the rank witness after removal. This is a ghost choice
// from the remaining ticket set, not an assumed next owner.
spec fn least(live:Set<u128>,k:u128)->bool {
    live.contains(k) && forall|j:u128| #[trigger] live.contains(j) ==> k<=j
}

spec fn front(live:Set<u128>)->u128 {
    if live.len()==0 {0u128} else {choose|k:u128| #[trigger] least(live,k)}
}

proof fn find_head(live:Set<u128>)
    requires live.len()>0,
    ensures least(live,front(live)),
    decreases live.len(),
{
    let k=live.choose();
    assert(live.contains(k));
    let rest=live.remove(k);
    assert(rest.len()+1==live.len());
    if rest.len()>0 {
        find_head(rest);
        let m=front(rest);
        let h=if k<m {k} else {m};
        assert forall|j:u128| #[trigger] live.contains(j) implies h<=j by {
            if k!=j {assert(rest.contains(j));}
        }
        assert(least(live,h));
    } else {
        assert forall|j:u128| #[trigger] live.contains(j) implies k<=j by {
            if k!=j {assert(rest.contains(j));assert(rest.len()>0);}
        }
        assert(least(live,k));
    }
    assert(exists|j:u128| #[trigger] least(live,j));
}


// Establish the initial temporal state from the physical registration.
// The caller supplies the full selected and reserved populations in
// the same lock scope as the queue and ticket counter.
fn start_wait<W>(waiting:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,writer:bool,available:usize,reserved:usize,
    Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:Ghost<Prefix>)
    requires btree_map_wf(old(waiting)),fresh(old(waiting)@,*old(next)),
        old(ticket).is_none(),*old(next)<u128::MAX,available<=reserved,reserved==overdue.len(),
        forall|k:u128| #[trigger] selected.contains(k) ==> k<*old(next),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        covers(old(waiting)@.dom(),selected,demand(writer,available as nat)),
    ensures btree_map_wf(final(waiting)),fresh(final(waiting)@,*final(next)),
        *final(next)==*old(next)+1,*final(ticket)==Some(*old(next)),
        final(waiting)@==old(waiting)@.insert(*old(next),wake),
        valid(out@),out@.target==*old(next),out@.live.contains(out@.target),
        out@.writer==writer,out@.available==available,
        out@.selected==selected,out@.overdue==overdue,
        out@.live==final(waiting)@.dom().union(selected),
        !out@.selected.contains(out@.target),!out@.overdue.contains(out@.target),
{
    let ready=unreserved(available,reserved)>0;
    let retired=registrations::pending(waiting,next,ticket,wake,ready);
    assert(retired.is_none());
    let ghost target=*old(next);
    let ghost live=waiting@.dom().union(selected);
    let ghost initial=Prefix{target,writer,live,overdue,selected,available,head:front(live)};
    proof {
        let keys=old(waiting)@.dom();
        assert forall|k:u128| #[trigger] overdue.contains(k) implies k<target by {
            if !selected.contains(k) {assert(old(waiting)@.contains_key(k));}
        }
        assert(ahead(overdue,target) =~= overdue);
        join_waiting(keys,selected,overdue,target,demand(writer,available as nat));
        assert(waiting@.dom() =~= keys.insert(target));
        assert(live.difference(selected) =~= keys.insert(target));
        assert(live.contains(target));
        assert(live.len()>0);
        find_head(live);
        assert forall|k:u128| #[trigger] live.contains(k) implies initial.head<=k<=target by {
            if !selected.contains(k) && k!=target {assert(old(waiting)@.contains_key(k));}
        }
        assert(overdue.subset_of(live));
        assert(selected.subset_of(live));
        assert(valid(initial));
    }
    Ghost(initial)
}

fn refresh_wait<W>(waiting:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,Ghost(q):Ghost<Prefix>)->(out:W)
    requires btree_map_wf(old(waiting)),fresh(old(waiting)@,*old(next)),valid(q),
        old(ticket).is_some(),old(waiting)@.contains_key(old(ticket).unwrap()),
    ensures btree_map_wf(final(waiting)),fresh(final(waiting)@,*final(next)),
        *final(next)==*old(next),*final(ticket)==*old(ticket),
        out==old(waiting)@[old(ticket).unwrap()],
        final(waiting)@==old(waiting)@.insert(old(ticket).unwrap(),wake),
        final(waiting)@.dom()==old(waiting)@.dom(),step(q,q,Event::Other),
{
    let old_wake=registrations::pending(waiting,next,ticket,wake,false);
    assert(waiting@.dom() =~= old(waiting)@.dom());
    old_wake.unwrap()
}

spec fn cancel_event(q:Prefix,id:u128)->Event {
    if id<=q.target {Event::Cancel(id)} else {Event::Other}
}

fn physical_cancel<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    ticket:&mut Option<u128>,reserved_after:usize,sleepers:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<W>,Option<(u128,W)>,bool,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        writer==q.writer,used<=limit,
        if writer {q.available==limit-used} else {q.available==used},
        old(ticket).is_some(),old(waiting)@.dom().union(selected).contains(old(ticket).unwrap()),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
    ensures btree_map_wf(final(waiting)),final(ticket).is_none(),
        step(q,out.3@,cancel_event(q,old(ticket).unwrap())),
        out.3@.live==q.live.remove(old(ticket).unwrap()),
        out.3@.overdue==q.overdue.remove(old(ticket).unwrap()),
        ({
            let id=old(ticket).unwrap();
            let chosen=match out.1 {
                None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
            };
            &&& out.3@.selected==through(chosen,q.target)
            &&& out.3@.live==through(final(waiting)@.dom().union(chosen),q.target)
        }),
{
    let ghost id=ticket.unwrap();
    let (retired,forward,notify,marked)=cancel_live(waiting,writer,used,limit,ticket,
        reserved_after,sleepers,Ghost(selected),Ghost(overdue));
    let ghost chosen=match forward {
        None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
    };
    let ghost now=q.live.remove(id);
    let ghost t=Prefix{live:now,selected:through(chosen,q.target),head:front(now),
        overdue:through(marked@,q.target),..q};
    proof {
        let live=old(waiting)@.dom().union(selected);
        assert(through(live.remove(id),q.target) =~= now);
        assert(t.overdue =~= q.overdue.remove(id));
        assert(t.overdue.subset_of(now));
        assert(t.selected.subset_of(now));
        if now.contains(q.target) {
            assert(now.len()>0);
            find_head(now);
            assert forall|k:u128| #[trigger] now.contains(k) implies t.head<=k<=q.target by {
                assert(q.live.contains(k));
            }
            covered_prefix(waiting@.dom(),chosen,q.target,demand(writer,q.available as nat));
        }
        assert(valid(t));
        if id<=q.target {
            assert(q.live.contains(id));
            assert(!now.contains(id));
        } else {
            assert(now =~= q.live);
            assert(q.selected.subset_of(t.selected));
            assert(q.overdue =~= t.overdue);
        }
    }
    (retired,forward,notify,Ghost(t))
}

spec fn poll_event(q:Prefix,id:u128,granted:bool)->Event {
    if id<=q.target {Event::Poll(id)}
    else if granted {Event::Later} else {Event::Other}
}

spec fn projected(q:Prefix,id:u128,granted:bool,chosen:Set<u128>,marked:Set<u128>)->Prefix {
    let now=if granted {q.live.remove(id)} else {q.live};
    Prefix{
        live:now,selected:through(chosen,q.target),head:front(now),
        overdue:through(marked,q.target),
        available:if granted {(q.available-1) as usize} else {q.available},
        ..q
    }
}

// A later selected owner can consume only surplus units, even when
// there are younger reservations not represented in the prefix.
proof fn selected_step(q:Prefix,id:u128,granted:bool,live:Set<u128>,
    selected:Set<u128>,overdue:Set<u128>,waiting:Set<u128>,chosen:Set<u128>,marked:Set<u128>)
    requires valid(q),q.live.contains(q.target),selected.contains(id),selected.subset_of(live),
        overdue.subset_of(live),
        q.live==through(live,q.target),q.selected==through(selected,q.target),
        q.overdue==through(overdue,q.target),
        granted==(q.available>ahead(overdue,id).len()),
        selected.remove(id).subset_of(chosen),
        waiting.union(chosen)==if granted {live.remove(id)} else {live},
        marked==if granted {overdue.remove(id)} else {overdue.insert(id)},
        covers(waiting,chosen,demand(q.writer,if granted {(q.available-1) as nat} else {q.available as nat})),
    ensures ({
        let t=projected(q,id,granted,chosen,marked);
        &&& step(q,t,poll_event(q,id,granted))
        &&& t.live==through(waiting.union(chosen),q.target)
    }),
{
    let t=projected(q,id,granted,chosen,marked);
    assert(t.live =~= through(waiting.union(chosen),q.target));
    assert(t.overdue.subset_of(t.live));
    assert(t.selected.subset_of(t.live));
    if t.live.contains(q.target) {
        assert(t.live.len()>0);
        find_head(t.live);
        assert forall|k:u128| #[trigger] t.live.contains(k) implies t.head<=k<=q.target by {
            assert(q.live.contains(k));
        }
        covered_prefix(waiting,chosen,q.target,demand(q.writer,t.available as nat));
    }
    assert(valid(t));
    if id<=q.target {
        assert(q.selected.contains(id));
        assert(q.live.contains(id));
        assert(ahead(q.overdue,id) =~= ahead(overdue,id));
        if granted {
            assert(!t.live.contains(id));
        } else {
            assert(t.overdue.contains(id));
            assert(q.overdue.subset_of(t.overdue));
            assert(q.selected.remove(id).subset_of(t.selected));
        }
    } else {
        assert(t.live =~= q.live);
        assert(t.overdue =~= q.overdue);
        assert(q.selected.subset_of(t.selected));
        if granted {
            assert(q.overdue.subset_of(ahead(overdue,id)));
            vstd::set_lib::lemma_len_subset(q.overdue,ahead(overdue,id));
        }
    }
}

fn physical_selected<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    id:u128,wake:W,available:usize,older:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(bool,Option<W>,Option<(u128,W)>,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        writer==q.writer,used<=limit,available==q.available,
        if writer {available==limit-used} else {available==used},
        older==ahead(overdue,id).len(),selected.contains(id),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
    ensures btree_map_wf(final(waiting)),out.0==(available>older),
        step(q,out.3@,poll_event(q,id,out.0)),
        out.0 ==> out.1==Some(wake),
        !out.0 ==> out.1.is_none() && final(waiting)@.contains_key(id) && final(waiting)@[id]==wake,
        ({
            let chosen=match out.2 {
                None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
            };
            &&& out.3@.selected==through(chosen,q.target)
            &&& out.3@.live==through(final(waiting)@.dom().union(chosen),q.target)
        }),
{
    let granted=admits(available,older);
    let ghost live=old(waiting)@.dom().union(selected);
    assert(!waiting@.contains_key(id));
    let (retired,forward,marked)=if granted {
        let next=finish_turn(waiting,writer,used,limit,id,Ghost(selected));
        (Some(wake),next,Ghost(overdue.remove(id)))
    } else {
        let (next,marked)=covered_retry(waiting,id,wake,available,Ghost(overdue),Ghost(selected),Ghost(writer));
        (None,next,marked)
    };
    let ghost chosen=match forward {
        None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
    };
    proof {
        if let Some((k,_))=forward {
            assert(old(waiting)@.dom().contains(k));
            assert(!selected.contains(k));
        }
        assert(selected.subset_of(live));
        assert(selected.remove(id).subset_of(chosen));
        if granted {
            assert(waiting@.dom().union(chosen) =~= live.remove(id));
        } else {
            assert(waiting@.dom().union(chosen) =~= live);
        }
        selected_step(q,id,granted,live,selected,overdue,waiting@.dom(),chosen,marked@);
    }
    (granted,retired,forward,Ghost(projected(q,id,granted,chosen,marked@)))
}

// An operation without an earlier selection can consume one unit only
// on the surplus branch. A fresh ticket is above the fixed target, so
// waiting does not enter the prefix. This does not cover a batch swap.
fn physical_fresh(available:usize,reserved:usize,exhausted:bool,
    Ghost(q):Ghost<Prefix>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(bool,Ghost<Prefix>))
    requires valid(q),q.live.contains(q.target),available==q.available,
        reserved==overdue.len(),q.overdue==through(overdue,q.target),
    ensures out.0==(!exhausted && available>reserved),
        step(q,out.1@,if out.0 {Event::Later} else {Event::Other}),
        out.1@.live==q.live,out.1@.overdue==q.overdue,out.1@.selected==q.selected,
        !out.0 ==> out.1@==q,
{
    let ready=unreserved(available,reserved)>0;
    if ready && !exhausted {
        let ghost t=Prefix{available:(q.available-1) as usize,..q};
        proof {
            assert(q.overdue.subset_of(overdue));
            vstd::set_lib::lemma_len_subset(q.overdue,overdue);
            assert(demand(q.writer,t.available as nat)<=demand(q.writer,q.available as nat));
            let keys=q.live.difference(q.selected);
            assert forall|k:u128| #[trigger] keys.contains(k) implies
                demand(q.writer,t.available as nat)<=ahead(q.selected,k).len() by {
                assert(demand(q.writer,q.available as nat)<=ahead(q.selected,k).len());
            }
            assert(valid(t));
        }
        (true,Ghost(t))
    } else {
        (false,Ghost(q))
    }
}

// These projections retain younger map entries. The finite prefix is
// fixed by the ticket, not by the current population of the queue.
fn first_loss<W>(waiting:&mut BTreeMap<u128,W>,id:u128,wake:W,
    Ghost(q):Ghost<Prefix>)->(after:Ghost<Prefix>)
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        q.head==id,q.selected.contains(id),q.available==0,
        !old(waiting)@.contains_key(id),
    ensures btree_map_wf(final(waiting)),
        final(waiting)@==old(waiting)@.insert(id,wake),
        step(q,after@,Event::Poll(id)),after@.overdue.contains(id),
        !after@.selected.contains(id),
{
    let (forward,marked)=restore_retry(waiting,id,wake,0,Ghost(q.overdue));
    assert(forward.is_none());
    let ghost t=Prefix{overdue:marked@,selected:q.selected.remove(id),..q};
    assert(t.overdue.subset_of(t.live));
    assert(t.selected.subset_of(t.live));
    assert(valid(t));
    Ghost(t)
}

fn first_supply<W>(waiting:&mut BTreeMap<u128,W>,id:u128,
    Ghost(q):Ghost<Prefix>)->(out:(W,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        q.head==id,!q.selected.contains(id),q.available==0,
        old(waiting)@.contains_key(id),
        forall|k:u128| #[trigger] old(waiting)@.contains_key(k) ==> id<=k,
    ensures btree_map_wf(final(waiting)),
        out.0==old(waiting)@[id],final(waiting)@==old(waiting)@.remove(id),
        step(q,out.1@,Event::Supply),out.1@.selected.contains(id),
{
    assert(!Map::<u128,W>::empty().contains_key(id));
    let (ticket,wake)=extract(waiting).unwrap();
    assert(ticket==id);
    let ghost t=Prefix{selected:q.selected.insert(id),available:1,..q};
    proof {
        assert(t.selected.subset_of(t.live));
        let sleepers=t.live.difference(t.selected);
        assert forall|k:u128| #[trigger] sleepers.contains(k) implies
            1<=ahead(t.selected,k).len() by {
            assert(q.live.contains(k));
            assert(id<k);
            assert(ahead(t.selected,k).contains(id));
        }
        assert(valid(t));
    }
    (wake,Ghost(t))
}

spec fn queue_next()->ActionPred<Turn> {
    |s:Turn,t:Turn|step(s.q,t.q,t.last)
}

spec fn done()->StatePred<Turn> {
    |s:Turn|!s.q.live.contains(s.q.target)
}

spec fn phase(q:Prefix)->nat {
    if q.overdue.contains(q.head) {
        if q.available==0 {1nat} else {0nat}
    } else if q.selected.contains(q.head) {2nat} else {3nat}
}

spec fn remaining(s:Turn)->nat {
    if done()(s) {0nat}
    else {4*s.q.live.len()+phase(s.q)}
}

spec fn role(s:Turn)->Role {
    if done()(s) {Role::Done}
    else if phase(s.q)==1 || phase(s.q)==3 {Role::Supply}
    else {Role::Owner(s.q.head)}
}

spec fn service()->ActionPred<Turn> {
    |s:Turn,t:Turn|match role(s) {
        Role::Supply=>t.last==Event::Supply,
        Role::Owner(k)=>t.last==Event::Poll(k) || (cfg!(ignore_retry) && t.last==Event::Other),
        Role::Done=>true,
    }
}

spec fn duties()->progress::Duties<Turn,Role> {
    progress::Duties{next:queue_next(),service:service(),
        role:|s:Turn|role(s),rank:|s:Turn|remaining(s)}
}

proof fn selected_head(q:Prefix)
    requires valid(q),q.live.contains(q.target),
    ensures q.available>0 ==> q.selected.contains(q.head),
{
    if q.available>0 {
        assert forall|k:u128| #[trigger] q.selected.contains(k) implies q.head<=k by {
            assert(q.live.contains(k));
        }
        oldest_selected(q.live.difference(q.selected),q.selected,q.head,q.writer,q.available as nat);
    }
}

proof fn descent(s:Turn,t:Turn)
    requires queue_next()(s,t),
    ensures remaining(t)<=remaining(s),
        service()(s,t) && remaining(s)>0 ==> remaining(t)<remaining(s),
        remaining(s)==remaining(t) ==> role(s)==role(t),
        done()(s)==(remaining(s)==0),done()(t)==(remaining(t)==0),
{
    if !done()(s) {
        assert(s.q.live.len()>0);
        selected_head(s.q);
        assert(ahead(s.q.overdue,s.q.head) =~= Set::empty());
        match t.last {
            Event::Poll(k)=>{assert(s.q.live.contains(k));},
            Event::Cancel(k)=>{assert(s.q.live.contains(k));},
            _=>{},
        }
        if s.q.live==t.q.live {
            assert(s.q.live.contains(t.q.head));
            assert(t.q.live.contains(s.q.head));
            assert(s.q.head==t.q.head);
            selected_head(t.q);
            if s.q.overdue.contains(s.q.head) {
                assert(s.q.overdue.len()>0);
            }
        }
    }
    if !done()(t) {assert(t.q.live.len()>0);}
}

spec fn registered()->StatePred<Turn> {
    |s:Turn|!done()(s)
}

proof fn registered_ticket_resolves(model:TempPred<Turn>)
    requires model.entails(always(lift_action(queue_next()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duties().duty(r))),
    ensures model.entails(lift_state(registered()).leads_to(always(lift_state(done())))),
{
    assert forall|s:Turn| #[trigger] enabled(service())(s) by {
        let last=match role(s) {
            Role::Owner(k)=>Event::Poll(k),
            Role::Supply=>Event::Supply,
            Role::Done=>Event::Other,
        };
        assert(service()(s,Turn{last,..s}));
    }
    assert forall|s:Turn,t:Turn| #[trigger] queue_next()(s,t) implies {
        &&& remaining(t)<=remaining(s)
        &&& service()(s,t) && remaining(s)>0 ==> remaining(t)<remaining(s)
        &&& remaining(s)==remaining(t) ==> role(s)==role(t)
        &&& done()(s)==(remaining(s)==0) && done()(t)==(remaining(t)==0)
    } by {descent(s,t);}
    duties().settle(model,registered(),done());
}

// Recover the actual terminating edge. Once this ticket disappears,
// later events may overwrite Turn::last, so eventual absence alone is
// not an observation of the poll that consumed a unit.
spec fn retained()->ActionPred<Turn> {
    |s:Turn,t:Turn|!done()(s) ==> t.last!=Event::Cancel(s.q.target)
}

spec fn terminal(persistent:bool)->ActionPred<Turn> {
    |s:Turn,t:Turn|!done()(s) && done()(t) && (
        (!persistent && t.last==Event::Cancel(s.q.target)) ||
        (t.last==Event::Poll(s.q.target) && s.q.selected.contains(s.q.target)
            && s.q.available>ahead(s.q.overdue,s.q.target).len()
            && t.q.available+1==s.q.available)
    )
}

proof fn crossing(s:Turn,t:Turn,persistent:bool)
    requires queue_next()(s,t),!done()(s),done()(t),
        persistent ==> cfg!(admit_target_cancellation) || retained()(s,t),
    ensures terminal(persistent)(s,t),
{
    match t.last {
        Event::Poll(k)=>{assert(k==s.q.target);},
        Event::Cancel(k)=>{assert(k==s.q.target);},
        _=>{assert(false);},
    }
}

proof fn locate_exit(e:Execution<Turn>,i:nat,n:nat,persistent:bool)
    requires always(lift_action(queue_next())).satisfied_by(e),
        persistent ==> always(lift_action(retained())).satisfied_by(e),
        !done()(e.suffix(i).head()),done()(e.suffix(i+n).head()),
    ensures eventually(lift_action(terminal(persistent))).satisfied_by(e.suffix(i)),
    decreases n,
{
    assert(n>0);
    let j=(n-1) as nat;
    let before=e.suffix(i+j);
    if done()(before.head()) {
        locate_exit(e,i,j,persistent);
    } else {
        assert(lift_action(queue_next()).satisfied_by(e.suffix(i+j)));
        if persistent {assert(lift_action(retained()).satisfied_by(e.suffix(i+j)));}
        assert(before.head_next()==e.suffix(i+n).head());
        crossing(before.head(),before.head_next(),persistent);
        assert(lift_action(terminal(persistent)).satisfied_by(e.suffix(i).suffix(j)));
    }
}

proof fn specialize(model:TempPred<Turn>,claim:TempPred<Turn>,e:Execution<Turn>)
    requires model.entails(claim),model.satisfied_by(e),
    ensures claim.satisfied_by(e),
{
    assert(model.implies(claim).satisfied_by(e));
}

proof fn terminal_service(model:TempPred<Turn>,persistent:bool)
    requires model.entails(always(lift_action(queue_next()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duties().duty(r))),
        persistent ==> model.entails(always(lift_action(retained()))),
    ensures model.entails(lift_state(registered()).leads_to(lift_action(terminal(persistent)))),
{
    registered_ticket_resolves(model);
    let waiting=lift_state(registered());
    let absent=always(lift_state(done()));
    let edge=lift_action(terminal(persistent));
    assert forall|e:Execution<Turn>| #[trigger] model.satisfied_by(e) implies
        waiting.leads_to(edge).satisfied_by(e) by {
        specialize(model,waiting.leads_to(absent),e);
        specialize(model,always(lift_action(queue_next())),e);
        if persistent {specialize(model,always(lift_action(retained())),e);}
        assert forall|i:nat| #[trigger] waiting.implies(eventually(edge)).satisfied_by(e.suffix(i)) by {
            if waiting.satisfied_by(e.suffix(i)) {
                assert(waiting.implies(eventually(absent)).satisfied_by(e.suffix(i)));
                assert(eventually(absent).satisfied_by(e.suffix(i)));
                let n=choose|n:nat| #[trigger] absent.satisfied_by(e.suffix(i).suffix(n));
                assert(absent.satisfied_by(e.suffix(i).suffix(n)));
                assert(lift_state(done()).satisfied_by(e.suffix(i).suffix(n).suffix(0)));
                assert(done()(e.suffix(i+n).head()));
                locate_exit(e,i,n,persistent);
            }
        }
    }
}
}
