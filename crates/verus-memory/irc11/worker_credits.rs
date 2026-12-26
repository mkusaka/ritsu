// The inbox holder tracks a count that includes already published
// returns. Only reservations still held by a task carry a linear point.
include!("worker_returns.rs");
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};

verus! {
type Reservation=GhostPointsTo<nat,()>;
tracked struct Credits {
    tracked auth:GhostMapAuth<nat,()>,
    ghost next:nat,
}

spec fn ledger(c:&Credits)->bool {
    forall|k:nat| #[trigger] c.auth@.dom().contains(k) ==> k<c.next
}
spec fn balance(c:&Credits,s:&State,live:usize)->bool {
    &&& ledger(c)
    &&& c.auth@.dom().len()+s.n==live
}
proof fn issue(tracked c:&mut Credits)->(tracked h:Reservation)
    requires ledger(old(c)),
    ensures ledger(final(c)),final(c).auth.id()==old(c).auth.id(),
        h.id()==final(c).auth.id(),h.key()==old(c).next,
        final(c).auth@.dom().len()==old(c).auth@.dom().len()+1,
{
    let ghost k=c.next;
    assert(!c.auth@.contains_key(k));
    let tracked h=c.auth.insert(k,());
    c.next=k+1;
    assert(c.auth@.dom() =~= old(c).auth@.dom().insert(k));
    assert forall|j:nat| #[trigger] c.auth@.dom().contains(j) implies j<c.next by {
        if j!=k {assert(old(c).auth@.dom().contains(j));}
    }
    h
}

proof fn consume(tracked c:&mut Credits,tracked h:Reservation)
    requires ledger(old(c)),h.id()==old(c).auth.id(),
    ensures ledger(final(c)),final(c).auth.id()==old(c).auth.id(),
        final(c).auth@.dom().len()+1==old(c).auth@.dom().len(),
{
    h.agree(&c.auth);
    let ghost k=h.key();
    assert(c.auth@.dom().contains(k));
    c.auth.delete_points_to(h);
    assert(c.auth@.dom() =~= old(c).auth@.dom().remove(k));
    assert forall|j:nat| #[trigger] c.auth@.dom().contains(j) implies j<c.next by {
        assert(old(c).auth@.dom().contains(j));
    }
}

fn return_credit(cell:&Returns,Tracked(s):Tracked<&mut State>,Tracked(c):Tracked<&mut Credits>,
    Tracked(h):Tracked<Reservation>,Tracked(vs):Tracked<&mut ViewSeen>,Ghost(live):Ghost<usize>)
    ->(wake:bool)
    requires inv(cell,old(s)),balance(old(c),old(s),live),h.id()==old(c).auth.id(),
    ensures inv(cell,final(s)),balance(final(c),final(s),live),final(c).auth.id()==old(c).auth.id(),
        final(s).n==old(s).n+1,posted(final(s)),recorded(final(s),final(vs)@),wake==final(s).action.unwrap().previous,
{
    proof {consume(c,h);}
    assert(s.n<live);
    publish(cell,Tracked(s),Tracked(vs),Ghost(live as nat))
}

// After draining the destination, the two locked counts change
// together. A transfer consumes the old shard's right and issues a
// new one, so a later return cannot spend the old right a second time.
fn retag(source:&mut usize,destination:&mut usize,cap:usize,
    Tracked(from):Tracked<&mut Credits>,Tracked(to):Tracked<&mut Credits>,
    Tracked(src):Tracked<&State>,Tracked(dst):Tracked<&State>,Tracked(h):Tracked<Reservation>)
    ->(out:Tracked<Reservation>)
    requires balance(old(from),src,*old(source)),balance(old(to),dst,*old(destination)),
        h.id()==old(from).auth.id(),*old(destination)<cap,
    ensures balance(final(from),src,*final(source)),balance(final(to),dst,*final(destination)),
        final(from).auth.id()==old(from).auth.id(),final(to).auth.id()==old(to).auth.id(),
        out@.id()==final(to).auth.id(),*final(source)+1==*old(source),
        *final(destination)==*old(destination)+1,*final(destination)<=cap,
{
    proof {consume(from,h);}
    let tracked fresh=issue(to);
    math::transfer(source,destination);
    Tracked(fresh)
}
}

verus! {
// Reconcile prior returns first. Rejection preserves the source point.
// On success this client exercises the transferred job's eventual
// return and one further drain, which need not observe the latest write.
fn transfer_then_return(cell:&Returns,source:&mut usize,destination:&mut usize,cap:usize,
    Tracked(from):Tracked<&mut Credits>,Tracked(to):Tracked<&mut Credits>,
    Tracked(src):Tracked<&State>,Tracked(dst):Tracked<&mut State>,Tracked(h):Tracked<Reservation>,
    Tracked(scanner):Tracked<&mut ViewSeen>,Tracked(worker):Tracked<&mut ViewSeen>)
    ->(out:Result<bool,Tracked<Reservation>>)
    requires inv(cell,old(dst)),balance(old(from),src,*old(source)),balance(old(to),old(dst),*old(destination)),
        h.id()==old(from).auth.id(),*old(destination)<=cap,
    ensures inv(cell,final(dst)),balance(final(from),src,*final(source)),
        balance(final(to),final(dst),*final(destination)),*final(destination)<=cap,
        final(from).auth.id()==old(from).auth.id(),final(to).auth.id()==old(to).auth.id(),
        *final(destination)+old(dst).n==*old(destination)+final(dst).n,
        match out {
            Err(right)=>right@==h && *final(source)==*old(source) && *final(destination)==cap,
            Ok(_)=>*final(source)+1==*old(source),
        },
{
    drain(cell,destination,Tracked(&mut *dst),Tracked(&mut *scanner));
    if *destination==cap {return Err(Tracked(h));}
    let moved=retag(source,destination,cap,Tracked(&mut *from),Tracked(&mut *to),
        Tracked(src),Tracked(&*dst),Tracked(h));
    let wake=return_credit(cell,Tracked(&mut *dst),Tracked(&mut *to),moved,Tracked(worker),Ghost(*destination));
    drain(cell,destination,Tracked(dst),Tracked(scanner));
    Ok(wake)
}
}

verus! {
// The shard is open and the caller owns the inbox lock. Failure
// reconciles available returns but cannot mint a new reservation.
fn admit(cell:&Returns,live:&mut usize,cap:usize,Tracked(s):Tracked<&mut State>,
    Tracked(c):Tracked<&mut Credits>,Tracked(scanner):Tracked<&mut ViewSeen>)
    ->(out:Option<Tracked<Reservation>>)
    requires inv(cell,old(s)),balance(old(c),old(s),*old(live)),*old(live)<=cap,
    ensures inv(cell,final(s)),balance(final(c),final(s),*final(live)),*final(live)<=cap,
        final(c).auth.id()==old(c).auth.id(),
        final(s).n>0 ==> final(s).pt==old(s).pt && final(s).last==old(s).last,
        match out {
            Some(h)=>h@.id()==final(c).auth.id() &&
                *final(live)+old(s).n==*old(live)+final(s).n+1,
            None=>*final(live)==cap && *final(c)==*old(c),
        },
{
    drain(cell,live,Tracked(&mut *s),Tracked(scanner));
    if *live==cap {return None;}
    math::admit_live(live);
    let tracked h=issue(c);
    Some(Tracked(h))
}

// Even if a previous release was initially missed, a successful
// admission followed by an immediate cancellation leaves exactly the
// prior number of unreturned jobs.
fn cancel_admission(cell:&Returns,live:&mut usize,cap:usize,Tracked(s):Tracked<&mut State>,
    Tracked(c):Tracked<&mut Credits>,Tracked(scanner):Tracked<&mut ViewSeen>,Tracked(worker):Tracked<&mut ViewSeen>)
    ->(out:Option<bool>)
    requires inv(cell,old(s)),balance(old(c),old(s),*old(live)),*old(live)<=cap,
    ensures inv(cell,final(s)),balance(final(c),final(s),*final(live)),*final(live)<=cap,
        final(c).auth.id()==old(c).auth.id(),
        *final(live)+old(s).n==*old(live)+final(s).n,
        out.is_none() ==> *final(live)==cap,
{
    let Some(h)=admit(cell,live,cap,Tracked(&mut *s),Tracked(&mut *c),Tracked(scanner)) else {return None;};
    Some(return_credit(cell,Tracked(s),Tracked(c),h,Tracked(worker),Ghost(*live)))
}
}

verus! {
// An open worker accepts or rejects each request. Completion consumes
// one outstanding point. Shutdown services every remaining owner and
// a final drain after joining the completed producer views.
fn lifecycle(cap:usize,operations:Vec<bool>)->(out:usize)
    ensures out==0,
{
    let (pending,Tracked(pt),_,Ghost(base))=PAtomicWeakUsize::new(0);
    let (parked_full,Tracked(gate),_,Ghost(gbase))=PAtomicWeakBool::new(false);
    let cell=Returns{pending,parked_full};
    let tracked mut s=State{pt,gate,n:0,base,last:base,gbase,glast:gbase,flag:false,action:None};
    let tracked (auth,_)=GhostMapAuth::<nat,()>::new(Map::empty());
    let tracked mut c=Credits{auth,next:0};
    let tracked mut owned=Map::<usize,Reservation>::tracked_empty();
    let tracked mut scanner=ViewSeen::new();
    let tracked mut joined=ViewSeen::new();
    let mut live=0usize;
    let mut held=0usize;
    let mut i=0usize;
    while i<operations.len() || held>0
        invariant i<=operations.len(),live<=cap,inv(&cell,&s),balance(&c,&s,live),
            held==c.auth@.dom().len(),s.n>0 ==> recorded(&s,joined@),
            forall|k:usize| #[trigger] owned.dom().contains(k)==(k<held),
            forall|k:usize| #[trigger] owned.dom().contains(k) ==> owned[k].id()==c.auth.id(),
        decreases operations.len()-i,held,
    {
        let submit=if i<operations.len() {
            let b=operations[i];
            i+=1;
            b
        } else {false};
        if submit {
            let next=admit(&cell,&mut live,cap,Tracked(&mut s),Tracked(&mut c),Tracked(&mut scanner));
            if let Some(right)=next {
                let Tracked(h)=right;
                proof {owned.tracked_insert(held,h);}
                held+=1;
            }
        } else if held>0 {
            held-=1;
            assert(owned.dom().contains(held));
            assert(owned[held].id()==c.auth.id());
            let tracked h=owned.tracked_remove(held);
            let tracked mut worker=ViewSeen::new();
            let _=return_credit(&cell,Tracked(&mut s),Tracked(&mut c),Tracked(h),Tracked(&mut worker),Ghost(live));
            proof {
                let v=worker@;
                let earlier=joined@;
                joined=joined.join(worker);
                ThreadView::join_contains(earlier,v);
                s.pt.get_timestamp_monotonic(joined@,v);
            }
        }
    }
    assert(owned.dom() =~= Set::empty());
    assert(s.n==live);
    drain(&cell,&mut live,Tracked(&mut s),Tracked(&mut joined));
    assert(s.n==0);
    live
}
}
