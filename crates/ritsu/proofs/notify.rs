include!("credit_handles.rs");

verus! {
// Every published signal is either stored, assigned to one live ticket,
// consumed or explicitly merged. The queue counts only unselected tickets.
spec fn accounted<W>(q:Map<u128,W>,live:Set<u128>,next:u128,free:usize,
                      published:nat,consumed:nat,merged:nat)->bool {
    &&& notified(q,free)
    &&& selected_prefix(q,live)
    &&& q.dom().subset_of(live)
    &&& forall|id:u128| #[trigger] live.contains(id) ==> id<next
    &&& published+q.dom().len()==consumed+merged+live.len()+free
}

proof fn empty_notify<W>(q:Map<u128,W>,raised:bool)
    requires q==Map::<u128,W>::empty(),
    ensures accounted(q,Set::empty(),0,if raised {1usize} else {0usize},
        if raised {1nat} else {0nat},0,0),
{
    assert(q.dom() =~= Set::<u128>::empty());
}

proof fn count_signal<W>(before:Map<u128,W>,free:usize,after:Map<u128,W>,available:usize,
                        wake:Option<(u128,W)>)
    requires notified(before,free),given(before,free,after,available,wake,true),
    ensures after.dom().subset_of(before.dom()),
        available+before.dom().len()+(if free>0 {1int} else {0int})==free+after.dom().len()+1,
{
    if let Some((key,_))=wake {
        assert(after.dom() =~= before.dom().remove(key));
    }
}

fn issue<W>(q:&mut BTreeMap<u128,W>,free:&mut usize,next:u128,Ghost(live):Ghost<Set<u128>>,
    Ghost(p):Ghost<nat>,Ghost(c):Ghost<nat>,Ghost(m):Ghost<nat>)->(wake:Option<(u128,W)>)
    requires btree_map_wf(old(q)),accounted(old(q)@,live,next,*old(free),p,c,m),
    ensures btree_map_wf(final(q)),given(old(q)@,*old(free),final(q)@,*final(free),wake,true),
        accounted(final(q)@,live,next,*final(free),p+1,c,if *old(free)>0 {m+1} else {m}),
{
    let wake=signal(q,free);
    proof {count_signal(old(q)@,*old(free),q@,*free,wake);}
    wake
}

fn wait_signal<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    free:&mut usize,wake:W,Ghost(live):Ghost<Set<u128>>,Ghost(p):Ghost<nat>,
    Ghost(c):Ghost<nat>,Ghost(m):Ghost<nat>)->(out:(bool,Option<W>))
    requires btree_map_wf(old(q)),accounted(old(q)@,live,*old(next),*old(free),p,c,m),
        *old(next)<u128::MAX || old(ticket).is_some() || *old(free)>0,old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),out.0==final(ticket).is_none(),
        *final(next)==*old(next)+if old(ticket).is_none() && !out.0 {1int}else{0int},
        accounted(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),*final(free),
            p,if out.0 {c+1} else {c},m),
        old(ticket).is_none() ==> out.0==(*old(free)>0),
        out.0 ==> out.1==Some(wake) && final(q)@==old(q)@,
        !out.0 ==> *final(ticket)==if old(ticket).is_some() {*old(ticket)}else{Some(*old(next))},
        !out.0 ==> final(q)@==old(q)@.insert(final(ticket).unwrap(),wake)
            && out.1==if old(ticket).is_some() {Some(old(q)@[old(ticket).unwrap()])} else {None},
        old(ticket).is_some() ==> final(q)@.dom()==old(q)@.dom()
            && out.0==!old(q)@.contains_key(old(ticket).unwrap()),
        old(ticket).is_none() ==> final(q)@.dom()==if out.0 {
            old(q)@.dom()
        } else {old(q)@.dom().insert(*old(next))},
{
    let prior=*ticket;
    assert(fresh(q@,*next));
    let out=poll_credit(q,next,ticket,free,wake);
    proof {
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

fn withdraw_signal<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,free:&mut usize,
    next:u128,Ghost(live):Ghost<Set<u128>>,Ghost(p):Ghost<nat>,Ghost(c):Ghost<nat>,
    Ghost(m):Ghost<nat>)->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),accounted(old(q)@,live,next,*old(free),p,c,m),
        old(ticket).is_some(),live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),final(ticket).is_none(),
        accounted(final(q)@,live.remove(old(ticket).unwrap()),next,*final(free),p,c,
            if out.0.is_none() && *old(free)>0 {m+1} else {m}),
        out.0.is_some()==old(q)@.contains_key(old(ticket).unwrap()),
        if out.0.is_some() {
            final(q)@==old(q)@.remove(old(ticket).unwrap()) && out.1.is_none() && out.0==Some(old(q)@[old(ticket).unwrap()])
        } else {given(old(q)@,*old(free),final(q)@,*final(free),out.1,true)},
{
    let id=ticket.unwrap();
    let out=cancel_signal(q,ticket,free);
    proof {
        if old(q)@.contains_key(id) {
            assert(q@.dom() =~= old(q)@.dom().remove(id));
        } else {
            count_signal(old(q)@,*old(free),q@,*free,out.1);
            assert(old(q)@.dom().subset_of(live.remove(id)));
        }
    }
    out
}

fn consume_stored<W>(free:&mut usize,next:u128,Ghost(q):Ghost<Map<u128,W>>,
    Ghost(live):Ghost<Set<u128>>,Ghost(p):Ghost<nat>,Ghost(c):Ghost<nat>,Ghost(m):Ghost<nat>)
    ->(out:bool)
    requires accounted(q,live,next,*old(free),p,c,m),
    ensures accounted(q,live,next,*final(free),p,if out {c+1} else {c},m),
        out ==> q.is_empty(),out==(*old(free)>0),
{
    take_signal(free)
}
}
