verus! {
spec fn waiting_grant<P,W>(q:WakeRights<W>,id:u128,p:P)->Grant<P,W>{
    Grant{key:id,source:p,queue:q,transfer:Transfer::Waiting,debt:None,last:Change::Peer}
}

spec fn selected_grant<P,W>(s:Grant<P,W>,q:WakeRights<W>,last:Change<W>)->Grant<P,W>{
    let debt=if s.queue.contains_key(s.key) && !q.contains_key(s.key) {sent(last)} else {s.debt};
    Grant{queue:q,last,debt,..s}
}

spec fn polled_grant<P,W>(s:Grant<P,W>,q:WakeRights<W>,d:Option<Staged<P>>,wake:W,retired:Option<W>)
    ->Grant<P,W>{
    let transfer=match d {Some(g)=>Transfer::Armed(g),None=>Transfer::Waiting};
    Grant{queue:q,transfer,last:Change::Poll(wake,retired),..s}
}
spec fn finished_grant<P,W>(s:Grant<P,W>,q:WakeRights<W>,ok:bool,n:Option<W>)->Grant<P,W>{
    Grant{queue:q,transfer:Transfer::Returned(ok),last:Change::Return(ok,n),..s}
}

proof fn issued_grant<P,W>(s:Grant<P,W>,q:WakeRights<W>,n:Option<W>)
    requires valid_grant(s),dispatches(s.queue,q,n),
    ensures grant_step()(s,selected_grant(s,q,Change::Offer(n))),
        s.queue.contains_key(s.key) && !q.contains_key(s.key) ==> n==Some(s.queue[s.key].value()),
{
    assert forall|i:u128| #[trigger] q.contains_key(i) implies q[i].is_init() by {
        assert(s.queue.contains_key(i));
    }
}

proof fn withdrawn_grant<P,W>(s:Grant<P,W>,q:WakeRights<W>,id:u128,old:Option<W>,n:Option<W>)
    requires valid_grant(s),cancelled_observer(s.queue,q,id,old,n),id!=s.key,
    ensures grant_step()(s,selected_grant(s,q,Change::Withdraw(id,old,n))),
{
    if !s.queue.contains_key(id) { issued_grant(s,q,n); }
}

proof fn disposed_grant<P,W>(s:Grant<P,W>,q:WakeRights<W>,ok:bool,n:Option<W>)
    requires valid_grant(s),match s.transfer {Transfer::Armed(_)=>true,_=>false},
        if ok {s.queue==q && n.is_none()} else {dispatches(s.queue,q,n)},
    ensures grant_step()(s,finished_grant(s,q,ok,n)),
        s.debt.is_none() ==> grant_done()(finished_grant(s,q,ok,n)),
{
    if !ok {issued_grant(s,q,n);}
}
}

macro_rules! grant_repoll {
    ($name:ident,$pool:ident,$poll:ident,$link:ident,$armed:ident,$charged:ident) => {
        verus! {
            fn $name<P,W>(s:&mut $pool<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
                Ghost(a):Ghost<Grant<P,W>>,source:&mut Option<P>,ticket:&mut Option<u128>,
                Tracked(h):Tracked<Waiting<P>>,wake:W)
                ->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
                requires old(s).inv(),witnesses(old(s).queue@,*old(r)),valid_grant(a),
                    a.queue==*old(r),a.transfer==Transfer::Waiting,
                    h.id()==old(s).live@.id(),h.key()==a.key,h.value()==a.source,
                    *old(ticket)==Some(a.key),*old(source)==Some(a.source),
                ensures final(s).inv(),$link(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
                    pending_handle(&final(s).live@,out.1@,*final(ticket),a.source),
                    final(s).live@@.dom()==advance(old(s).live@@.dom(),*old(ticket),*final(ticket)),
                    final(s).$charged@@.dom().len()==old(s).$charged@@.dom().len()
                        +if out.0.is_some() {1nat}else{0nat},
                    grant_step()(a,polled_grant(a,*final(r),out.0,wake,out.2)),
                    out.0.is_some()==!a.queue.contains_key(a.key),
                    if let Some(d)=out.0 {
                        &&& final(s).$armed(&d) && d.pool==*old(source)
                        &&& final(ticket).is_none() && final(source).is_none()
                        &&& out.2==Some(wake) && *final(r)==*old(r)
                    } else {
                        &&& *final(source)==*old(source) && *final(ticket)==*old(ticket)
                        &&& final(r).contains_key(a.key) && final(r)[a.key].value()==wake
                        &&& out.2==Some(a.queue[a.key].value())
                    },
            {
                let out=$poll(s,Tracked(r),source,ticket,Tracked(Some(h)),wake);
                out
            }
        }
    };
}
grant_repoll!(repoll_permit_history,Pool,poll_permit,same_pool,staged,held);
grant_repoll!(repoll_signal_history,Signals,poll_signal,linked,armed,staged);

include!("../../ritsu/proofs/shared/finish.rs");

verus! {
spec fn acknowledged<P,W>(s:Grant<P,W>,w:W)->Grant<P,W>{
    Grant{debt:None,last:Change::Resolve(w),..s}
}

fn signal_recipient<P,W,F,A:FnOnce(W)->Option<F>,B:FnOnce(W)->Option<F>>(
    Ghost(s):Ghost<Grant<P,W>>,observer:W,unwinding:bool,guarded:A,ordinary:B)->(out:Option<F>)
    requires valid_grant(s),s.debt==Some(observer),
        if unwinding {guarded.requires((observer,))} else {ordinary.requires((observer,))},
        unwinding ==> forall|r:Option<F>| #[trigger] guarded.ensures((observer,),r) ==> r.is_none(),
    ensures grant_step()(s,acknowledged(s,observer)),
        if unwinding {out.is_none() && guarded.ensures((observer,),out)}
        else {ordinary.ensures((observer,),out)},
{
    finish_one(observer,unwinding,guarded,ordinary)
}

fn finish_permit_history<P,W>(s:&mut Pool<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(a):Ghost<Grant<P,W>>,d:Staged<P>,ok:bool)->(out:(Result<Permit<P>,P>,Option<W>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),valid_grant(a),a.queue==*old(r),
        a.transfer==Transfer::Armed(d),old(s).staged(&d),
    ensures final(s).inv(),same_pool(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        grant_step()(a,finished_grant(a,*final(r),ok,out.1)),final(s).live==old(s).live,
        match out.0 {
            Ok(p)=>ok && final(s).owns(&p) && p.pool==a.source && p.grant@==d.grant@
                && *final(s)==*old(s) && out.1.is_none() && *final(r)==*old(r),
            Err(p)=>!ok && p==a.source && final(s).held@@==old(s).held@@.remove(d.grant@.key())
                && final(s).held@@.dom().len()+1==old(s).held@@.dom().len()
                && dispatches(*old(r),*final(r),out.1),
        },
{
    if ok {
        proof {disposed_grant(a,*r,true,None);}
        (Ok(s.expose(d)),None)
    } else {
        let (p,wake)=return_registered(s,Tracked(r),d.pool.unwrap(),d.grant);
        proof {disposed_grant(a,*r,false,wake);}
        (Err(p),wake)
    }
}

fn finish_signal_history<P,W>(s:&mut Signals<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(a):Ghost<Grant<P,W>>,d:Staged<P>,ok:bool)->(out:(P,Option<W>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),valid_grant(a),a.queue==*old(r),
        a.transfer==Transfer::Armed(d),old(s).armed(&d),
    ensures final(s).inv(),linked(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        grant_step()(a,finished_grant(a,*final(r),ok,out.1)),
        final(s).staged@@==old(s).staged@@.remove(d.grant@.key()),out.0==a.source,
        final(s).published==old(s).published,final(s).live==old(s).live,
        ok==(final(s).consumed@>old(s).consumed@),
        old(s).free>0 ==> final(s).free==old(s).free,
        final(s).merged@==old(s).merged@+if !ok && old(s).free>0 {1nat}else{0nat},
        if ok {*final(r)==*old(r) && out.1.is_none()} else {dispatches(*old(r),*final(r),out.1)},
{
    let (p,wake)=resolve_registered(s,Tracked(r),d,ok);
    proof {disposed_grant(a,*r,ok,wake);}
    (p,wake)
}
}

verus! {
// A callback that reports a fault can finish after both staging and
// disposal. The charge must already have been returned in either branch.
fn permit_cycle<W>(wake:W,recheck:W,ok:bool)->(out:(W,Ghost<W>,usize))
    ensures out.0==wake && out.1@==recheck && out.2==1,
{
    let mut s=Pool::<u64,PPtr<W>>::new(1);
    let mut source=Some(7u64);
    let permit=s.fast(&mut source).unwrap();
    let tracked mut r=Map::<u128,PointsTo<W>>::tracked_empty();
    assert(s.queue@.dom() =~= Set::empty());
    assert(s.free==0);
    let mut ticket=None;
    let mut incoming=Some(7u64);
    let (_,Tracked(h),_)=poll_permit(&mut s,Tracked(&mut r),&mut incoming,&mut ticket,Tracked(None),wake);
    assert(r.dom() =~= set![0u128]);
    let ghost a=waiting_grant(r,0,7u64);
    let (_,notify)=return_registered(&mut s,Tracked(&mut r),permit.pool,permit.grant);
    proof {issued_grant(a,r,notify);}
    let ghost b=selected_grant(a,r,Change::Offer(notify));
    assert(!r.contains_key(0) && notify==Some(wake));
    let (stage,_,old)=repoll_permit_history(&mut s,Tracked(&mut r),Ghost(b),
        &mut incoming,&mut ticket,Tracked(h.tracked_unwrap()),recheck);
    assert(s.live@@.dom() =~= Set::empty());
    let ghost c=polled_grant(b,r,stage,recheck,old);
    let (p,failed,n)=dispose_permit(&mut s,Tracked(&mut r),Ghost(c),stage.unwrap(),
        old.unwrap(),false,|_:W| None::<()>,
        |_observer:W|->(f:Option<()>) ensures f.is_none()==ok, {if ok {None}else{Some(())}},
        |_:W| {});
    assert(failed.is_none()==ok && n@.is_none());
    let ghost done=finished_grant(c,r,ok,n@);
    assert(grant_work(done)==1);
    if let Ok(charged)=p {
        let _=return_registered(&mut s,Tracked(&mut r),charged.pool,charged.grant);
    }
    let fault=signal_recipient::<u64,W,W,_,_>(Ghost(done),notify.unwrap(),false,|_:W|None,|w:W|->(f:Option<W>) ensures f==Some(w), {Some(w)});
    assert(grant_done()(acknowledged(done,wake)));
    assert(r.is_empty());
    assert(s.held@@.dom().len()==0);
    assert(s.held@@.is_empty());
    (fault.unwrap(),Ghost(recheck),s.free)
}
}

verus! {
// A second publication during disposal remains one stored signal. A
// failed delivery merges its returned credit instead of losing the new one.
fn notification_cycle<W>(wake:W,recheck:W,ok:bool)->(out:(Ghost<W>,usize))
    ensures out.0@==recheck && out.1==1,
{
    let mut s=Signals::<u64,PPtr<W>>::new(false);
    let tracked mut r=Map::<u128,PointsTo<W>>::tracked_empty();
    assert(s.queue@.dom() =~= Set::empty());
    let mut ticket=None;
    let mut source=Some(7u64);
    let (_,Tracked(h),_)=poll_signal(&mut s,Tracked(&mut r),&mut source,&mut ticket,Tracked(None),wake);
    assert(r.dom() =~= set![0u128]);
    let ghost a=waiting_grant(r,0,7u64);
    let notify=publish_registered(&mut s,Tracked(&mut r));
    proof {issued_grant(a,r,notify);}
    let ghost b=selected_grant(a,r,Change::Offer(notify));
    assert(!r.contains_key(0) && notify==Some(wake));
    let _=signal_recipient::<u64,W,W,_,_>(Ghost(b),notify.unwrap(),false,|_:W|None,|_:W|None);
    let ghost seen=acknowledged(b,wake);
    let (stage,_,old)=repoll_signal_history(&mut s,Tracked(&mut r),Ghost(seen),
        &mut source,&mut ticket,Tracked(h.tracked_unwrap()),recheck);
    assert(s.live@@.dom() =~= Set::empty());
    let ghost c=polled_grant(seen,r,stage,recheck,old);
    assert(r.is_empty());
    let again=publish_registered(&mut s,Tracked(&mut r));
    proof {issued_grant(c,r,again);}
    let ghost d=selected_grant(c,r,Change::Offer(again));
    let ghost prior=s.merged@;
    assert(old==Some(recheck));
    let (_,failed,n)=dispose_signal(&mut s,Tracked(&mut r),Ghost(d),stage.unwrap(),
        old.unwrap(),false,|_:W| None::<()>,
        |_observer:W|->(f:Option<()>) ensures f.is_none()==ok, {if ok {None}else{Some(())}},
        |_:W| {});
    assert(failed.is_none()==ok && n@.is_none());
    assert(s.merged@==prior+if ok {0nat}else{1nat});
    assert(grant_done()(finished_grant(d,r,ok,n@)));
    (Ghost(recheck),s.free)
}
}

verus! {
// Acquire::poll_grant arms Delivery before retiring the unused observer.
// On ordinary disposal failure, Drop releases the same charge during
// unwinding. Any resulting peer notification then uses the guarded adapter.
fn dispose_permit<P,W,F,A:FnOnce(W)->Option<F>,B:FnOnce(W)->Option<F>,C:FnOnce(W)>(
    s:&mut Pool<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(a):Ghost<Grant<P,W>>,d:Staged<P>,unused:W,unwinding:bool,
    guarded:A,ordinary:B,forward:C)
    ->(out:(Result<Permit<P>,P>,Option<F>,Ghost<Option<W>>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),valid_grant(a),a.queue==*old(r),
        a.transfer==Transfer::Armed(d),old(s).staged(&d),
        a.last==Change::Poll(unused,Some(unused)),
        if unwinding {guarded.requires((unused,))} else {ordinary.requires((unused,))},
        unwinding ==> forall|failure:Option<F>| #[trigger] guarded.ensures((unused,),failure)
            ==> failure.is_none(),
        forall|peer:W| #[trigger] forward.requires((peer,)),
    ensures final(s).inv(),same_pool(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).live==old(s).live,
        if unwinding {out.1.is_none() && guarded.ensures((unused,),out.1)}
            else {ordinary.ensures((unused,),out.1)},
        ({
            let end=finished_grant(a,*final(r),out.1.is_none(),out.2@);
            &&& grant_step()(a,end)
            &&& grant_work(end)+1==grant_work(a)
            &&& grant_done()(end)==a.debt.is_none()
        }),
        match out.0 {
            Ok(p)=>out.1.is_none() && final(s).owns(&p) && p.pool==a.source
                && p.grant@==d.grant@ && *final(s)==*old(s) && *final(r)==*old(r) && out.2@.is_none(),
            Err(p)=>out.1.is_some() && p==a.source
                && final(s).held@@==old(s).held@@.remove(d.grant@.key())
                && final(s).held@@.dom().len()+1==old(s).held@@.dom().len()
                && dispatches(*old(r),*final(r),out.2@),
        },
        out.2@.is_some() ==> forward.ensures((out.2@.unwrap(),),()),
{
    let failure=finish_one(unused,unwinding,guarded,ordinary);
    let (permit,peer)=finish_permit_history(s,Tracked(&mut *r),Ghost(a),d,failure.is_none());
    let ghost sent=peer;
    proof {
        let end=finished_grant(a,*r,failure.is_none(),sent);
        service_step(a,end);
        assert(!end.queue.contains_key(end.key));
    }
    if let Some(w)=peer {
        finish_one(w,true,forward,|_:W| {});
    }
    (permit,failure,Ghost(sent))
}
}

verus! {
// A signal may be republished after staging and before the result of
// observer retirement is applied. Resolve against the current inventory.
fn dispose_signal<P,W,F,A:FnOnce(W)->Option<F>,B:FnOnce(W)->Option<F>,C:FnOnce(W)>(
    s:&mut Signals<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(a):Ghost<Grant<P,W>>,d:Staged<P>,unused:W,unwinding:bool,
    guarded:A,ordinary:B,forward:C)
    ->(out:(P,Option<F>,Ghost<Option<W>>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),valid_grant(a),a.queue==*old(r),
        a.transfer==Transfer::Armed(d),old(s).armed(&d),
        if unwinding {guarded.requires((unused,))} else {ordinary.requires((unused,))},
        unwinding ==> forall|failure:Option<F>| #[trigger] guarded.ensures((unused,),failure)
            ==> failure.is_none(),
        forall|peer:W| #[trigger] forward.requires((peer,)),
    ensures final(s).inv(),linked(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).live==old(s).live,
        if unwinding {out.1.is_none() && guarded.ensures((unused,),out.1)}
            else {ordinary.ensures((unused,),out.1)},
        ({
            let end=finished_grant(a,*final(r),out.1.is_none(),out.2@);
            &&& grant_step()(a,end)
            &&& grant_work(end)+1==grant_work(a)
            &&& grant_done()(end)==a.debt.is_none()
        }),
        final(s).staged@@==old(s).staged@@.remove(d.grant@.key()),out.0==a.source,
        final(s).published==old(s).published,
        out.1.is_none()==(final(s).consumed@>old(s).consumed@),
        old(s).free>0 ==> final(s).free==old(s).free,
        final(s).merged@==old(s).merged@+if out.1.is_some() && old(s).free>0 {1nat}else{0nat},
        if out.1.is_none() {*final(r)==*old(r) && out.2@.is_none()}
            else {dispatches(*old(r),*final(r),out.2@)},
        out.2@.is_some() ==> forward.ensures((out.2@.unwrap(),),()),
{
    let failure=finish_one(unused,unwinding,guarded,ordinary);
    let (source,peer)=finish_signal_history(s,Tracked(&mut *r),Ghost(a),d,failure.is_none());
    let ghost sent=peer;
    proof {
        let end=finished_grant(a,*r,failure.is_none(),sent);
        service_step(a,end);
        assert(!end.queue.contains_key(end.key));
    }
    if let Some(w)=peer {
        finish_one(w,true,forward,|_:W| {});
    }
    (source,failure,Ghost(sent))
}
}
