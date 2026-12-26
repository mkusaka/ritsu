// Physical lifetime witness for the two strong rights and arbitrary weak
// cancellation handles of an inline remote task. The counters represent
// the Arc contract. They are not a proof of the standard library's Arc.
include!("../../verus-memory/proofs/strong.rs");
use vstd::atomic::PermissionUsize;
use vstd::simple_pptr::PointsTo;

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
        let seen=header.owners.load(Tracked(&strong));
        let next=retained(seen).unwrap();
        let held=upgrade && external>0;
        if held {
            let acquired=header.owners.compare_exchange(Tracked(&mut strong),seen,next);
            assert(acquired.is_ok());
        }
        // Worker and observer may release in either order. If a weak
        // upgrade holds the last strong right, the payload is already gone.
        let payload=header.marker.take().unwrap();
        let first=header.owners.fetch_sub(Tracked(&mut strong),1);
        let one=owns_allocation(first); assert(!one);
        let second=header.owners.fetch_sub(Tracked(&mut strong),1);
        let two=owns_allocation(second);
        if held {
            assert(!two && header.marker.is_none());
            let last=header.owners.fetch_sub(Tracked(&mut strong),1);
            let three=owns_allocation(last); assert(three);
        } else {
            assert(two);
        }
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
