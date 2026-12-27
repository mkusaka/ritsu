// Physical lifetime witness for the two strong rights and arbitrary weak
// cancellation handles of a remote task. The counters represent
// the Arc contract. They are not a proof of the standard library's Arc.
include!("../../verus-memory/proofs/strong.rs");
use vstd::atomic::PermissionUsize;
use vstd::simple_pptr::PointsTo;
include!("../../verus-async/src/remote.rs");
macro_rules! check_worker {
    (pub fn arm<W>($w:ident:&mut Option<Option<W>>, $x:ident:W)->(bool,Option<W>) $register:block
     pub fn disarm<W>($a:ident:&mut Option<Option<W>>)->Option<W> $take:block
     $withdraw:item $close:item $publish:item $move:item $release:item) => {
        verus! {
            fn arm<W>($w:&mut Option<Option<W>>,$x:W)->(out:(bool,Option<W>))
                requires old($w).is_some(),
                ensures out==(true,old($w).unwrap()),*final($w)==Some(Some($x)),
            $register
            fn disarm<W>($a:&mut Option<Option<W>>)->(out:Option<W>)
                ensures final($a).is_none(),
                    out==match *old($a) {Some(x)=>x,None=>None::<W>},
            $take
        }
    }
}
remote_steps!(check_worker);

verus! {
struct Header {
    owners:PAtomicUsize,
    refs:PAtomicUsize,
    marker:Option<u64>,
}

pub struct Control {
    p:PPtr<Header>,
    owned:Tracked<PointsTo<Header>>,
    strong:Tracked<PermissionUsize>,
    weak:Tracked<PermissionUsize>,
}

impl Control {
    pub closed spec fn live(&self, id:u64, external:usize)->bool {
        &&& self.owned@.pptr()==self.p
        &&& self.owned@.is_init()
        &&& self.owned@.value().marker==Some(id)
        &&& self.strong@.id()==self.owned@.value().owners.id()
        &&& self.weak@.id()==self.owned@.value().refs.id()
        &&& self.strong@.value()==2
        &&& self.weak@.value()==external+1
    }

    pub fn allocate(id:u64, external:usize)->(out:Self)
        requires external<usize::MAX,
        ensures out.live(id,external),
    {
        let (owners,strong)=PAtomicUsize::new(2);
        let (refs,weak)=PAtomicUsize::new(external+1);
        let (p,owned)=PPtr::new(Header{owners,refs,marker:Some(id)});
        Control{p,owned,strong,weak}
    }

    pub fn identity(&self, Ghost(name):Ghost<u64>, external:usize)->(out:u64)
        requires self.live(name,external),
        ensures out==name,
    {
        self.p.borrow(Tracked(self.owned.borrow())).marker.unwrap()
    }

    // A split abort handle may upgrade before both releases, or pause
    // after reading the count until both releases have completed.
    pub fn retire(self,id:u64,external:usize,upgrade:bool)->(out:u64)
        requires self.live(id,external),
        ensures out==id,
    {
        let Control{p,owned:Tracked(mut owned),strong:Tracked(mut strong),weak:Tracked(mut weak)}=self;
        let header=p.borrow_mut(Tracked(&mut owned));
        let mut worker=Some(None::<u64>);
        let payload=header.marker.take().unwrap();
        let callback=disarm(&mut worker);
        let duplicate=disarm(&mut worker);
        assert(callback.is_none() && duplicate.is_none());
        let seen=header.owners.load(Tracked(&strong));
        let next=retained(seen).unwrap();
        let held=upgrade && external>0;
        if held {
            let acquired=header.owners.compare_exchange(Tracked(&mut strong),seen,next);
            assert(acquired.is_ok());
        }
        let first=header.owners.fetch_sub(Tracked(&mut strong),1);
        let one=owns_allocation(first); assert(!one);
        let second=header.owners.fetch_sub(Tracked(&mut strong),1);
        let mut final_owner=owns_allocation(second);
        if held {
            assert(!final_owner && header.marker.is_none());
            let old=header.owners.fetch_sub(Tracked(&mut strong),1);
            final_owner=owns_allocation(old);
        }
        assert(final_owner);
        assert(strong.value()==0);
        if external>0 {
            let late=header.owners.compare_exchange(Tracked(&mut strong),seen,next);
            assert(late==Err::<usize,usize>(0));
            let retry=retained(late.unwrap_err());
            assert(retry.is_none());
        }
        // The implicit weak right remains through destruction. Each stale
        // user handle can still read the zero count but cannot resurrect.
        let implicit=header.refs.fetch_sub(Tracked(&mut weak),1);
        let mut last=owns_allocation(implicit);
        let mut n=external;
        while n>0
            invariant
                n==weak.value(), last==(n==0),
                header.refs.id()==weak.id(), header.owners.id()==strong.id(),
                strong.value()==0, header.marker.is_none(),
            decreases n,
        {
            let retry=retained(header.owners.load(Tracked(&strong)));
            assert(!last && retry.is_none());
            let old=header.refs.fetch_sub(Tracked(&mut weak),1);
            last=owns_allocation(old);
            n-=1;
        }
        assert(last && weak.value()==0 && strong.value()==0);
        let empty=p.into_inner(Tracked(owned));
        assert(empty.marker.is_none());
        payload
    }
}
}

verus! {
// The optional relay is shared even by repeated compact splits. Only
// the observer and successful upgrades own a strong relay reference.
// All other relay holders survive destruction of the full control cell.
pub fn retire_observer(control:Control, id:u64, direct:usize, compact:usize, upgrade:bool)
    -> (out:u64)
    requires control.live(id,direct),compact<usize::MAX,
    ensures out==id,
{
    if compact==0 {
        return control.retire(id,direct,upgrade);
    }
    let (target,tail)=drain_relay(control,id,direct,compact,upgrade);
    let identity=target.retire(id,direct,upgrade);
    finish_relay(tail,compact);
    identity
}

// Keep the relay's implicit weak right until destruction of the
// observer's strong edge to the original receipt.
pub struct RelayTail {
    p:PPtr<Option<Control>>,
    slot:Tracked<PointsTo<Option<Control>>>,
    owners:PAtomicUsize,
    refs:PAtomicUsize,
    strong:Tracked<PermissionUsize>,
    weak:Tracked<PermissionUsize>,
    observed:usize,
    next:usize,
}

impl RelayTail {
    pub closed spec fn drained(&self,compact:usize)->bool {
        &&& 0<compact<usize::MAX
        &&& self.slot@.pptr()==self.p && self.slot@.is_init() && self.slot@.value().is_none()
        &&& self.owners.id()==self.strong@.id() && self.strong@.value()==0
        &&& self.refs.id()==self.weak@.id() && self.weak@.value()==compact+1
        &&& self.observed==1 && self.next==2
    }
}

pub fn drain_relay(control:Control,id:u64,direct:usize,compact:usize,upgrade:bool)
    ->(out:(Control,RelayTail))
    requires control.live(id,direct),0<compact<usize::MAX,
    ensures out.0==control,out.0.live(id,direct),out.1.drained(compact),
{
    let (p,Tracked(mut slot))=PPtr::new(Some(control));
    let (owners,Tracked(mut strong))=PAtomicUsize::new(1);
    let (refs,Tracked(weak))=PAtomicUsize::new(compact+1);
    let observed=owners.load(Tracked(&strong));
    let next=retained(observed).unwrap();
    if upgrade {
        let acquired=owners.compare_exchange(Tracked(&mut strong),observed,next);
        let previous=owners.fetch_sub(Tracked(&mut strong),1);
        let final_owner=owns_allocation(previous);
        assert(acquired.is_ok() && !final_owner);
        let target=p.borrow(Tracked(&slot)).as_ref().unwrap();
        let name=target.identity(Ghost(id),direct);
        assert(name==id);
    }
    let previous=owners.fetch_sub(Tracked(&mut strong),1);
    let release=owns_allocation(previous);
    assert(release && strong.value()==0);
    let target=p.borrow_mut(Tracked(&mut slot)).take().unwrap();
    (target,RelayTail{p,slot:Tracked(slot),owners,refs,strong:Tracked(strong),
        weak:Tracked(weak),observed,next})
}

pub fn finish_relay(tail:RelayTail,compact:usize)
    requires tail.drained(compact),
{
    let RelayTail{p,slot:Tracked(slot),owners,refs,strong:Tracked(mut strong),
        weak:Tracked(mut weak),observed,next}=tail;
    assert(weak.value()==compact+1 && slot.value().is_none());
    let implicit=refs.fetch_sub(Tracked(&mut weak),1);
    let early=owns_allocation(implicit);
    assert(!early);
    if cfg!(resurrect_relay_control) {
        let prior=owners.fetch_add(Tracked(&mut strong),1);
        assert(prior==0);
    }
    let late=owners.compare_exchange(Tracked(&mut strong),observed,next);
    assert(late==Err::<usize,usize>(0));
    let mut n=compact;
    while n>1
        invariant n==weak.value(), n>0, refs.id()==weak.id(),
        decreases n,
    {
        let old=refs.fetch_sub(Tracked(&mut weak),1);
        let result=owns_allocation(old);
        assert(!result);
        n-=1;
    }
    let old=refs.fetch_sub(Tracked(&mut weak),1);
    let final_weak=owns_allocation(old);
    assert(final_weak && weak.value()==0 && strong.value()==0);
    let empty=p.into_inner(Tracked(slot));
    assert(empty.is_none());
}
}

verus! {
// Split final task cleanup from an abort call that upgraded its handle
// before the task ended and has not returned. The same handle is still
// alive. This linear value can cross the reuse of an arena index.
pub struct Tail {
    control:Control,
    worker:Option<Option<u64>>,
    marker:u64,
}

impl Tail {
    pub closed spec fn drained(&self,name:u64)->bool {
        let c=&self.control;
        &&& c.owned@.pptr()==c.p && c.owned@.is_init()
        &&& c.owned@.value().marker.is_none()
        &&& self.worker.is_none() && self.marker==name
        &&& c.strong@.id()==c.owned@.value().owners.id()
        &&& c.weak@.id()==c.owned@.value().refs.id()
        &&& c.strong@.value()==1 && c.weak@.value()==2
    }

    pub fn drain(control:Control,Ghost(name):Ghost<u64>)->(out:Self)
        requires control.live(name,1),
        ensures out.drained(name),
    {
        let Control{p,owned:Tracked(mut owned),strong:Tracked(mut strong),weak}=control;
        let header=p.borrow_mut(Tracked(&mut owned));
        let tag=header.marker.unwrap();
        let mut worker=Some(None::<u64>);
        let armed=arm(&mut worker,tag);
        let paused=header.owners.fetch_add(Tracked(&mut strong),1);
        assert(armed.0 && paused==2);
        let marker=header.marker.take().unwrap();
        let callback=disarm(&mut worker);
        assert(callback==Some(marker));
        let executor=header.owners.fetch_sub(Tracked(&mut strong),1);
        let observer=header.owners.fetch_sub(Tracked(&mut strong),1);
        assert(executor==3 && observer==2);
        Tail{control:Control{p,owned:Tracked(owned),strong:Tracked(strong),weak},worker,marker}
    }
}

// A second stale abort can still acquire a strong reference until the
// paused call returns. Neither call can obtain the old callback.
pub fn request_after_reuse(tail:Tail,Ghost(name):Ghost<u64>)->(out:(u64,Option<u64>))
    requires tail.drained(name),
    ensures out==(name,None::<u64>),
{
    let Tail{control,mut worker,marker}=tail;
    let Control{p,owned:Tracked(owned),strong:Tracked(mut strong),weak:Tracked(mut weak)}=control;
    let header=p.borrow(Tracked(&owned));
    let seen=header.owners.load(Tracked(&strong));
    let next=retained(seen).unwrap();
    let claim=header.owners.compare_exchange(Tracked(&mut strong),seen,next);
    assert(claim.is_ok());
    if cfg!(stale_rearm_control) {worker=Some(Some(marker));}
    let callback=disarm(&mut worker);
    assert(callback.is_none());
    let temporary=header.owners.fetch_sub(Tracked(&mut strong),1);
    let paused=header.owners.fetch_sub(Tracked(&mut strong),1);
    assert(temporary==2 && paused==1 && strong.value()==0);
    let implicit=header.refs.fetch_sub(Tracked(&mut weak),1);
    assert(implicit==2 && weak.value()==1);
    let late=header.owners.compare_exchange(Tracked(&mut strong),seen,next);
    assert(late==Err::<usize,usize>(0));
    let retained_handle=header.refs.fetch_sub(Tracked(&mut weak),1);
    assert(retained_handle==1 && weak.value()==0 && strong.value()==0);
    let freed=p.into_inner(Tracked(owned));
    assert(freed.marker.is_none());
    (marker,callback)
}
}
