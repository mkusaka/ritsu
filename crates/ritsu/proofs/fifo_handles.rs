// Affine identities for the two directions. A token remains valid through
// detach and can be updated or consumed only by the owning future.
include!("fifo_rights.rs");
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};

verus! {
type Token<P>=GhostPointsTo<nat,(Option<u128>,P)>;
tracked struct Registry<P> {
    tracked live:GhostMapAuth<nat,(Option<u128>,P)>,
    ghost next:nat,
}

spec fn registered_ids<P>(r:&Registry<P>,m:Owners)->bool {
    &&& forall|f:nat| #[trigger] r.live@.contains_key(f) ==>
        f<r.next && assigned(m,f,r.live@[f].0)
    &&& forall|k:u128| #[trigger] m.contains_key(k) ==>
        r.live@.contains_key(m[k]) && r.live@[m[k]].0==Some(k)
}

spec fn bound_token<P,const SEND:bool>(r:&Registry<P>,h:&Token<P>,s:&Suspended<P,SEND>)->bool {
    &&& h.id()==r.live.id()
    &&& h.value().0==s.role.ticket
    &&& Some(h.value().1)==s.payload
}

proof fn fresh_registry<P>()->(tracked r:Registry<P>)
    ensures registered_ids(&r,Map::empty()),r.live@.is_empty(),
{
    let tracked (live,_)=GhostMapAuth::<nat,(Option<u128>,P)>::new(Map::empty());
    Registry{live,next:0}
}

proof fn reserve<P>(tracked r:&mut Registry<P>,m:Owners,v:P)->(tracked h:Token<P>)
    requires registered_ids(old(r),m),
    ensures final(r).next==old(r).next+1,registered_ids(final(r),m),h.id()==final(r).live.id(),
        final(r).live.id()==old(r).live.id(),h.key()==old(r).next,h.value()==(None::<u128>,v),
        !old(r).live@.contains_key(h.key()),assigned(m,h.key(),None),
        final(r).live@==old(r).live@.insert(h.key(),h.value()),
{
    let key=r.next;
    assert(!r.live@.contains_key(key));
    assert forall|k:u128| #[trigger] m.contains_key(k) implies m[k]!=key by {
        assert(r.live@.contains_key(m[k]));
    }
    let tracked h=r.live.insert(key,(None,v));
    r.next=key+1;
    assert forall|f:nat| #[trigger] r.live@.contains_key(f) implies
        f<r.next && assigned(m,f,r.live@[f].0) by {
        if f!=key {assert(old(r).live@.contains_key(f));}
    }
    h
}

proof fn valid_role<P,const SEND:bool>(tracked r:&Registry<P>,tracked h:&Token<P>,
    s:&Suspended<P,SEND>,m:Owners)
    requires registered_ids(r,m),bound_token(r,h,s),
    ensures assigned(m,h.key(),s.role.ticket),r.live@.contains_pair(h.key(),h.value()),
        s.payload.is_some(),
{
    h.agree(&r.live);
}

proof fn distinct<P>(tracked h:&mut Token<P>,tracked peer:&Token<P>)
    requires old(h).id()==peer.id(),
    ensures final(h).id()==old(h).id(),final(h)@==old(h)@,peer.key()!=final(h).key(),
{
    h.disjoint(peer);
}

// Updating a selected ticket changes its registration but leaves the
// future key and the private payload unchanged. A terminal turn consumes
// its token. No projected future can then present this handle again.
proof fn resolve<P>(tracked r:&mut Registry<P>,tracked h:Token<P>,
    m:Owners,after:Option<u128>)->(tracked out:Option<Token<P>>)
    requires registered_ids(old(r),m),old(r).live.id()==h.id(),
        advances(m,h.key(),h.value().0,after),
    ensures final(r).next==old(r).next,registered_ids(final(r),update(m,h.key(),h.value().0,after)),
        final(r).live.id()==old(r).live.id(),out.is_some()==after.is_some(),
        if let Some(k)=out {
            k.key()==h.key() && k.id()==h.id() && k.value()==(after,h.value().1) &&
            final(r).live@==old(r).live@.insert(k.key(),k.value())
        } else { final(r).live@==old(r).live@.remove(h.key()) },
{
    let f=h.key();
    let prior=h.value().0;
    let now=update(m,f,prior,after);
    h.agree(&r.live);
    let tracked out=if after.is_some() {
        let tracked mut token=h;
        token.update(&mut r.live,(after,h.value().1));
        assert(r.live@ =~= old(r).live@.insert(f,token.value()));
        Some(token)
    } else {
        r.live.delete_points_to(h);
        None
    };
    assert forall|g:nat| #[trigger] r.live@.contains_key(g) implies
        g<r.next && assigned(now,g,r.live@[g].0) by {
        if g!=f {
            assert(old(r).live@.contains_key(g));
            assert(assigned(m,g,old(r).live@[g].0));
        }
    }
    assert forall|k:u128| #[trigger] now.contains_key(k) implies
        r.live@.contains_key(now[k]) && r.live@[now[k]].0==Some(k) by {
        if after!=Some(k) {
            assert(m.contains_key(k) && now[k]==m[k] && prior!=Some(k));
            owner_at(m,f,prior,k);
        }
    }
    out
}

// Keep the same future payload in the external handle, the authoritative
// registry and the journal that owns the linear permission.
spec fn same_offers<P>(live:Map<nat,(Option<u128>,P)>,offers:Map<nat,P>)->bool {
    &&& live.dom()==offers.dom()
    &&& forall|f:nat| #[trigger] live.contains_key(f) ==> live[f].1==offers[f]
}
proof fn add_offer<P>(live:Map<nat,(Option<u128>,P)>,offers:Map<nat,P>,f:nat,t:Option<u128>,v:P)
    requires same_offers(live,offers),
    ensures same_offers(live.insert(f,(t,v)),offers.insert(f,v)),
{
    assert(live.insert(f,(t,v)).dom() =~= offers.insert(f,v).dom());
    assert forall|g:nat| #[trigger] live.insert(f,(t,v)).contains_key(g) implies
        live.insert(f,(t,v))[g].1==offers.insert(f,v)[g] by {
        if g!=f {assert(live.contains_key(g));}
    }
}

proof fn remove_offer<P>(live:Map<nat,(Option<u128>,P)>,offers:Map<nat,P>,f:nat)
    requires same_offers(live,offers),
    ensures same_offers(live.remove(f),offers.remove(f)),
{
    assert(live.remove(f).dom() =~= offers.remove(f).dom());
    assert forall|g:nat| #[trigger] live.remove(f).contains_key(g) implies
        live.remove(f)[g].1==offers.remove(f)[g] by {assert(live.contains_key(g));}
}

tracked struct Session<T> {
    tracked writes:Registry<PPtr<T>>,
    tracked reads:Registry<()>,
    tracked rights:Rights<T>,
}
spec fn coupled<T,W>(q:&Channel<PPtr<T>,W>,s:&Session<T>)->bool {
    &&& safe(q,&s.rights)
    &&& registered_ids(&s.writes,q.log@.wl)
    &&& registered_ids(&s.reads,q.log@.rl)
    &&& same_offers(s.writes.live@,q.log@.private)
}

fn begin_reader<T,W>(q:&Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>)
    ->(out:(Suspended<(),false>,Tracked<Token<()>>))
    requires coupled(q,old(s)),
    ensures out.1@.key()==old(s).reads.next,final(s).rights.fifo==old(s).rights.fifo,
        out.0.role.ticket.is_none(),
        final(s).writes==old(s).writes,final(s).reads.next==old(s).reads.next+1,
        final(s).reads.live@.dom()==old(s).reads.live@.dom().insert(old(s).reads.next),
        coupled(q,final(s)),bound_token(&final(s).reads,&out.1@,&out.0),
        final(s).reads.live.id()==old(s).reads.live.id(),
        final(s).writes.live.id()==old(s).writes.live.id(),
        !old(s).reads.live@.contains_key(out.1@.key()),
{
    let tracked h=reserve(&mut s.reads,q.log@.rl,());
    (suspend::<(),false>(()),Tracked(h))
}

fn launch<T,W>(limit:usize)->(out:(Channel<PPtr<T>,W>,Tracked<Session<T>>))
    requires limit>0,
    ensures out.0.readers@.is_empty(),out.0.writers@.is_empty(),coupled(&out.0,&out.1@),
        out.1@.reads.live@.is_empty(),out.1@.writes.live@.is_empty(),!out.0.closed,out.0.fifo@.len()==0,
{
    let (q,Tracked(rights))=start(limit);
    let tracked s=Session{writes:fresh_registry(),reads:fresh_registry(),rights};
    assert(s.writes.live@ =~= Map::empty());
    (q,Tracked(s))
}

fn begin_writer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,value:T)
    ->(out:(Suspended<PPtr<T>,true>,Tracked<Token<PPtr<T>>>))
    requires coupled(old(q),old(s)),
    ensures old(q).readers@==final(q).readers@,old(q).writers@==final(q).writers@,
        out.1@.key()==old(s).writes.next,final(s).rights.fifo==old(s).rights.fifo,out.0.role.ticket.is_none(),
        final(q).closed==old(q).closed,
        final(q).rd@==old(q).rd@,final(q).wd@==old(q).wd@,
        final(s).reads==old(s).reads,final(s).writes.next==old(s).writes.next+1,
        final(s).writes.live@.dom()==old(s).writes.live@.dom().insert(old(s).writes.next),
        coupled(final(q),final(s)),bound_token(&final(s).writes,&out.1@,&out.0),
        final(s).reads.live.id()==old(s).reads.live.id(),
        final(s).writes.live.id()==old(s).writes.live.id(),
        !old(s).writes.live@.contains_key(out.1@.key()),
        final(s).rights.private[out.1@.key()].value()==value,
{
    let ghost f=s.writes.next;
    assert(!s.writes.live@.contains_key(f));
    assert forall|k:u128| #[trigger] q.log@.wl.contains_key(k) implies q.log@.wl[k]!=f by {
        assert(s.writes.live@.contains_key(q.log@.wl[k]));
    }
    let state=new_offer(q,Tracked(&mut s.rights),value,Ghost(f));
    let tracked h=reserve(&mut s.writes,q.log@.wl,state.payload.unwrap());
    proof { add_offer(old(s).writes.live@,old(q).log@.private,f,None,state.payload.unwrap()); }
    (state,Tracked(h))
}

fn write_poll<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:&mut Suspended<PPtr<T>,true>,Tracked(h):Tracked<Token<PPtr<T>>>,wake:W,waited:bool)
    ->(out:(Option<Result<(),T>>,Tracked<Option<Token<PPtr<T>>>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),bound_token(&old(s).writes,&h,old(state)),
        old(q).can_poll(true,old(state).role.ticket),
        !waited ==> old(state).role.ticket.is_none() &&
            old(q).ready(true,None),
    ensures final(q).rd@==old(q).rd@,
        final(q).wd@==due_after(old(q).writers@,old(q).wd@,old(state).role.ticket,out.0.is_some()),
        watch_change(old(q).writers@,final(q).writers@,final(state).role.ticket,Some(wake),out.2,out.4),
        removal(old(q).readers@,final(q).readers@,out.3),out.0.is_none() ==> out.3.is_none(),
        final(q).closed==old(q).closed,
        final(s).reads==old(s).reads,final(s).writes.next==old(s).writes.next,
        old(s).writes.live@.contains_key(h.key()),
        out.0.is_some() ==> final(s).writes.live@.dom()==old(s).writes.live@.dom().remove(h.key()),
        out.0.is_none() ==> final(s).writes.live@.dom()==old(s).writes.live@.dom(),
        out.0.is_some()==final(state).role.ticket.is_none(),
        out.0.is_some()==(!queued(old(q).writers@,old(state).role.ticket)
            && old(q).ready(true,old(state).role.ticket)),
        out.0.is_some() && out.0.unwrap().is_ok() ==> final(s).rights.fifo==old(s).rights.fifo.push(old(s).rights.private[h.key()]),
        out.0.is_some() && out.0.unwrap().is_err() ==> old(q).closed && final(s).rights.fifo==old(s).rights.fifo,
        out.0.is_none() ==> queued(final(q).writers@,final(state).role.ticket),
        old(q).closed ==> out.0==Some(Err::<(),T>(old(s).rights.private[h.key()].value())),
        coupled(final(q),final(s)),final(s).reads.live.id()==old(s).reads.live.id(),
        final(s).writes.live.id()==old(s).writes.live.id(),
        out.0.is_some()==out.1@.is_none(),
        match out.1@ {
            Some(next)=>bound_token(&final(s).writes,&next,final(state)) && next.key()==h.key()
                && final(s).rights==old(s).rights,
            None=>!final(s).writes.live@.contains_key(h.key()) && !final(s).rights.private.contains_key(h.key()),
        },
{
    proof {valid_role(&s.writes,&h,state,q.log@.wl);}
    let ghost f=h.key();
    let ghost prior=q.log@.wl;
    assert(q.log@.private[f]==h.value().1);
    let (reply,old_wake,reader,writer)=poll_offer(q,Tracked(&mut s.rights),state,wake,waited,Ghost(f));
    let tracked new=resolve(&mut s.writes,h,prior,state.role.ticket);
    if reply.is_none() {
        assert(s.writes.live@.dom() =~= old(s).writes.live@.dom());
    }
    proof {
        if reply.is_some() {
            remove_offer(old(s).writes.live@,old(q).log@.private,f);
        } else {
            add_offer(old(s).writes.live@,old(q).log@.private,f,state.role.ticket,h.value().1);
            assert(old(q).log@.private.insert(f,h.value().1) =~= old(q).log@.private);
        }
    }
    (reply,Tracked(new),old_wake,reader,writer)
}

fn read_poll<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:&mut Suspended<(),false>,Tracked(h):Tracked<Token<()>>,wake:W)
    ->(out:(Option<Option<T>>,Tracked<Option<Token<()>>>,Option<W>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),bound_token(&old(s).reads,&h,old(state)),
            old(q).can_poll(false,old(state).role.ticket),
    ensures final(q).wd@==old(q).wd@,
        final(q).rd@==due_after(old(q).readers@,old(q).rd@,old(state).role.ticket,out.0.is_some()),
        watch_change(old(q).readers@,final(q).readers@,final(state).role.ticket,Some(wake),out.2,None),
        removal(old(q).writers@,final(q).writers@,out.3),out.0.is_none() ==> out.3.is_none(),
        final(q).closed==old(q).closed,
        final(s).writes==old(s).writes,final(s).reads.next==old(s).reads.next,
        old(s).reads.live@.contains_key(h.key()),
        out.0.is_some() ==> final(s).reads.live@.dom()==old(s).reads.live@.dom().remove(h.key()),
        out.0.is_none() ==> final(s).reads.live@.dom()==old(s).reads.live@.dom(),
        out.0.is_some()==final(state).role.ticket.is_none(),
        out.0.is_some()==(!queued(old(q).readers@,old(state).role.ticket)
            && old(q).ready(false,old(state).role.ticket)),
        out.0==Some(None::<T>) ==> final(s).rights.fifo==old(s).rights.fifo,
        out.0.is_some() && out.0.unwrap().is_some() ==> final(s).rights.fifo==old(s).rights.fifo.drop_first(),
        out.0.is_none() ==> queued(final(q).readers@,final(state).role.ticket),
        old(q).closed ==> out.0.is_some(),
        out.0.is_some() ==> out.0.unwrap()==if old(s).rights.fifo.len()==0 {None}
            else {Some(old(s).rights.fifo[0].value())},
        coupled(final(q),final(s)),final(s).reads.live.id()==old(s).reads.live.id(),
        final(s).writes.live.id()==old(s).writes.live.id(),
        out.0.is_some()==out.1@.is_none(),
        match out.1@ {
            Some(next)=>bound_token(&final(s).reads,&next,final(state)) && next.key()==h.key()
                && final(s).rights.fifo==old(s).rights.fifo,
            None=>!final(s).reads.live@.contains_key(h.key()),
        },
{
    proof {valid_role(&s.reads,&h,state,q.log@.rl);}
    let ghost prior=q.log@.rl;
    let (reply,old_wake,writer)=poll_receive(q,Tracked(&mut s.rights),state,wake,Ghost(h.key()));
    let tracked new=resolve(&mut s.reads,h,prior,state.role.ticket);
    if reply.is_none() {
        assert(s.reads.live@.dom() =~= old(s).reads.live@.dom());
    }
    assert(reply.is_none() ==> state.payload==Some(h.value().1));
    (reply,Tracked(new),old_wake,writer)
}

fn withdraw_writer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:Suspended<PPtr<T>,true>,Tracked(h):Tracked<Token<PPtr<T>>>)
    ->(out:(T,Option<W>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),bound_token(&old(s).writes,&h,&state),
    ensures watch_change(old(q).writers@,final(q).writers@,state.role.ticket,None,out.1,out.2),
        old(q).readers@==final(q).readers@,
        final(q).closed==old(q).closed,
        final(s).reads==old(s).reads,final(s).writes.next==old(s).writes.next,
        old(s).writes.live@.contains_key(h.key()),
        final(s).writes.live@.dom()==old(s).writes.live@.dom().remove(h.key()),
        coupled(final(q),final(s)),final(s).reads.live.id()==old(s).reads.live.id(),
        final(s).writes.live.id()==old(s).writes.live.id(),
        !final(s).writes.live@.contains_key(h.key()),!final(s).rights.private.contains_key(h.key()),
        out.0==old(s).rights.private[h.key()].value(),
        final(s).rights.fifo==old(s).rights.fifo,
{
    proof {valid_role(&s.writes,&h,&state,q.log@.wl);}
    let ghost f=h.key();
    assert(q.log@.private[f]==h.value().1);
    let ghost prior=q.log@.wl;
    let result=cancel_offer(q,Tracked(&mut s.rights),state,Ghost(f));
    proof {
        let tracked none=resolve(&mut s.writes,h,prior,None);
        assert(none.is_none());
        remove_offer(old(s).writes.live@,old(q).log@.private,f);
    }
    result
}

fn withdraw_reader<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:Suspended<(),false>,Tracked(h):Tracked<Token<()>>)
    ->(out:(Option<W>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),bound_token(&old(s).reads,&h,&state),
    ensures watch_change(old(q).readers@,final(q).readers@,state.role.ticket,None,out.0,out.1),
        old(q).writers@==final(q).writers@,
        final(q).closed==old(q).closed,
        final(s).writes==old(s).writes,final(s).reads.next==old(s).reads.next,
        old(s).reads.live@.contains_key(h.key()),
        final(s).reads.live@.dom()==old(s).reads.live@.dom().remove(h.key()),
        coupled(final(q),final(s)),final(s).reads.live.id()==old(s).reads.live.id(),
        final(s).writes.live.id()==old(s).writes.live.id(),
        !final(s).reads.live@.contains_key(h.key()),final(s).rights==old(s).rights,
{
    proof {valid_role(&s.reads,&h,&state,q.log@.rl);}
    let ghost prior=q.log@.rl;
    let result=cancel_receive(q,Tracked(&s.rights),state,Ghost(h.key()));
    proof {
        let tracked none=resolve(&mut s.reads,h,prior,None);
        assert(none.is_none());
    }
    result
}

fn close_session<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,discard:bool)
    ->(out:(Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>,Option<Vec<T>>))
    requires coupled(old(q),old(s)),
    ensures detached_maps(old(q).readers@,old(q).writers@,out.0),
        out.0.is_some()==!old(q).closed,
        coupled(final(q),final(s)),final(q).closed,
        final(s).reads==old(s).reads,final(s).writes==old(s).writes,
        final(s).rights.private==old(s).rights.private,
        !discard ==> final(s).rights.fifo==old(s).rights.fifo && out.1.is_none(),
        discard ==> final(s).rights.fifo.len()==0 && out.1.is_some() &&
            out.1.unwrap()@==view_values(old(s).rights.fifo),
{
    seal(q,Tracked(&mut s.rights),discard)
}

fn drain_session<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>)
    ->(out:(Vec<T>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),
    ensures removal(old(q).writers@,final(q).writers@,out.1),old(q).readers@==final(q).readers@,
        final(q).closed==old(q).closed,
        coupled(final(q),final(s)),final(s).reads==old(s).reads,final(s).writes==old(s).writes,
        final(s).rights.private==old(s).rights.private,
        final(s).rights.fifo.len()==0 && out.0@==view_values(old(s).rights.fifo),
{
    take_batch(q,Tracked(&mut s.rights))
}

proof fn settled<T,W>(q:&Channel<PPtr<T>,W>,s:&Session<T>)
    requires coupled(q,s),q.closed,q.fifo@.len()==0,s.reads.live@.is_empty(),s.writes.live@.is_empty(),
    ensures q.log@.wl.is_empty(),q.log@.rl.is_empty(),
        s.rights.fifo.len()==0,s.rights.private.is_empty(),
        q.log@.offered==q.log@.delivered.len()+q.log@.discarded.len()+
            q.log@.returned.len()+q.log@.cancelled.len(),
{
    assert(q.log@.private =~= Map::empty());
    assert(q.log@.rl =~= Map::empty());
    assert(q.log@.wl =~= Map::empty());
    no_outstanding_rights(q,&s.rights);
}
}
