use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
verus! {
type ShareBook=GhostMapAuth<int,bool>;
type ShareRight=GhostPointsTo<int,bool>;

// Nonnegative names survive selection; a fast grant gets a fresh negative name.
spec fn issued<W,V>(l:&Lock<W,V>,a:&ShareBook)->bool {
    forall|i:int| #[trigger] a@.contains_key(i) ==> -(l.fresh@ as int)<=i<l.next
}

struct Access {
    write:bool,
    ticket:Option<u128>,
    right:Tracked<Option<ShareRight>>,
}
impl Access {
    spec fn live<W,V>(self,l:&Lock<W,V>,a:&ShareBook)->bool {
        &&& owns(*l,self.ticket,self.write)
        &&& match self.right@ {
            None=>self.ticket.is_none(),
            Some(r)=>r.id()==a.id() && r.value()==self.write && self.ticket.is_some()
                && r.key()==self.ticket.unwrap() as int,
        }
    }
}

fn poll_access<W,V>(l:&mut Lock<W,V>,h:Access,w:W,Tracked(a):Tracked<&mut ShareBook>)
    ->(out:Result<Tracked<ShareRight>,Access>)
    requires old(l).valid(),issued(old(l),old(a)),h.live(old(l),old(a)),
        h.ticket.is_none() ==> old(l).next<u128::MAX,
    ensures final(l).valid(),issued(final(l),final(a)),final(a).id()==old(a).id(),
        match out {
            Ok(r)=>r@.id()==final(a).id() && r@.value()==h.write
                && final(l).held@.contains_key(r@.key()) && final(l).held@[r@.key()]==h.write
                && (h.ticket.is_some() ==> r@.key()==h.ticket.unwrap() as int),
            Err(next)=>next.live(final(l),final(a)) && next.write==h.write && next.ticket.is_some()
                && (h.ticket.is_some() ==> next.ticket==h.ticket),
        },
        h.ticket.is_some() ==> final(a)@==old(a)@,
        h.ticket.is_none() ==> final(a)@==old(a)@.insert(if out.is_ok() {
            -(old(l).fresh@ as int)-1} else {old(l).next as int},h.write),
{
    let Access{write,mut ticket,right:Tracked(right)}=h;
    let (ready,_,Ghost(name))=poll(l,&mut ticket,write,w);
    let tracked token=match right {
        Some(t)=>t,
        None=>a.insert(name,write),
    };
    if ready {Ok(Tracked(token))} else {Err(Access{write,ticket,right:Tracked(Some(token))})}
}

fn drop_access<W,V>(l:&mut Lock<W,V>,h:Access,Tracked(a):Tracked<&mut ShareBook>)
    requires old(l).valid(),issued(old(l),old(a)),h.live(old(l),old(a)),
        h.ticket.is_some() && !old(l).queue@.contains_key(h.ticket.unwrap()) && h.write ==> old(l).value.is_some(),
    ensures final(l).valid(),issued(final(l),final(a)),final(a).id()==old(a).id(),
        match h.ticket {
            None=>*final(l)==*old(l) && final(a)@==old(a)@,
            Some(k)=>!final(l).queue@.contains_key(k) && !final(l).held@.contains_key(k as int)
                && final(a)@==old(a)@.remove(k as int),
        },
{
    let Access{write,mut ticket,right:Tracked(right)}=h;
    if ticket.is_some() {
        cancel(l,&mut ticket,write);
        proof {a.delete_points_to(right.tracked_unwrap());}
    }
}

fn drop_share<W,V>(l:&mut Lock<W,V>,write:bool,guard:&mut Option<V>,
    Tracked(a):Tracked<&mut ShareBook>,Tracked(r):Tracked<ShareRight>)
    requires old(l).valid(),issued(old(l),old(a)),r.id()==old(a).id(),r.value()==write,
        old(l).held@.contains_key(r.key()),old(l).held@[r.key()]==write,!old(l).cloned@.contains(r.key()),
        write ==> old(l).value.is_none() && old(guard).is_some(),
    ensures final(l).valid(),issued(final(l),final(a)),final(a).id()==old(a).id(),
        !final(l).held@.contains_key(r.key()),final(a)@==old(a)@.remove(r.key()),
{
    release(l,write,guard,Ghost(r.key()));
    proof {a.delete_points_to(r);}
}
}
