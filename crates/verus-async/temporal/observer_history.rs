// Several callbacks may run concurrently and re-register while a
// previous callback is detached. Identity is registration order, not
// Waker equality or a pointer address that might later be reused.
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
use vstd::simple_pptr::PointsTo;

verus! {
type Receipt<W>=GhostPointsTo<nat,(W,bool)>;
struct Detached<W> {
    ptr:PPtr<W>,
    owner:Tracked<PointsTo<W>>,
    wake:bool,
    receipt:Tracked<Receipt<W>>,
}
struct History<W> {
    slot:Option<PPtr<W>>,
    owner:Tracked<Option<PointsTo<W>>>,
    values:Ghost<Seq<W>>,
    modes:Ghost<Map<nat,bool>>,
    pending:Tracked<GhostMapAuth<nat,(W,bool)>>,
}

impl<W> History<W> {
    spec fn valid(&self)->bool {
        &&& self.slot.is_some()==self.owner@.is_some()
        &&& if let Some(p)=self.owner@ {
            &&& p.is_init() && self.slot==Some(p.pptr()) && self.values@.len()>0
            &&& p.value()==self.values@.last()
        } else {true}
        &&& forall|k:nat| #[trigger] self.modes@.contains_key(k) ==
            (k<self.values@.len() && (k+1<self.values@.len() || self.slot.is_none()))
        &&& forall|k:nat| #[trigger] self.pending@@.contains_key(k) ==>
            self.modes@.contains_key(k) && self.pending@@[k]==(self.values@[k as int],self.modes@[k])
    }

    spec fn phase(&self,k:nat)->Observer {
        if !self.modes@.contains_key(k) {Observer::Stored}
        else if self.pending@@.contains_key(k) {Observer::Detached(self.modes@[k])}
        else {Observer::Finished(self.modes@[k])}
    }

    spec fn owns(&self,d:&Detached<W>)->bool {
        &&& d.receipt@.id()==self.pending@.id()
        &&& d.owner@.is_init() && d.owner@.pptr()==d.ptr
        &&& d.receipt@.value()==(d.owner@.value(),d.wake)
    }

    fn new()->(out:Self)
        ensures out.valid(),out.values@.len()==0,out.pending@@.is_empty(),
    {
        let tracked (pending,_)=GhostMapAuth::new(Map::empty());
        Self{slot:None,owner:Tracked(None),values:Ghost(Seq::empty()),
            modes:Ghost(Map::empty()),pending:Tracked(pending)}
    }

    // A replacement and a claim have the same transfer rule. A
    // replacement always starts a distinct generation.
    fn exchange(&mut self,replacement:Option<W>,wake:bool)->(out:Option<Detached<W>>)
        requires old(self).valid(),wake ==> replacement.is_none(),
        ensures final(self).valid(),final(self).pending@.id()==old(self).pending@.id(),
            final(self).slot.is_some()==replacement.is_some(),
            final(self).values@==if let Some(w)=replacement {old(self).values@.push(w)} else {old(self).values@},
            out.is_some()==old(self).slot.is_some(),
            if let Some(d)=out {
                let k=d.receipt@.key();
                &&& final(self).owns(&d) && d.wake==wake
                &&& k+1==old(self).values@.len()
                &&& d.owner@.value()==old(self).values@.last()
                &&& detach(wake)(old(self).phase(k),final(self).phase(k))
            } else {final(self).pending@==old(self).pending@},
            forall|k:nat| k<old(self).values@.len() ==> #[trigger] final(self).phase(k)==
                if old(self).phase(k)==Observer::Stored {Observer::Detached(wake)} else {old(self).phase(k)},
    {
        let ghost n=self.values@.len();
        let tracked mut right=None;
        let incoming=match replacement {
            Some(w)=>{
                let (p,Tracked(t))=PPtr::new(w);
                proof {right=Some(t);}
                self.values=Ghost(self.values@.push(w));
                Some(p)
            },
            None=>None,
        };
        let prior=displace(&mut self.slot,incoming,wake);
        let mut before=Tracked(right);
        std::mem::swap(&mut self.owner,&mut before);
        let mut result=None;
        if let Some(ptr)=prior {
            let ghost k=(n-1) as nat;
            assert(!self.modes@.contains_key(k));
            assert(!self.pending@@.contains_key(k));
            let tracked owner=before.get().tracked_unwrap();
            let tracked token=self.pending.borrow_mut().insert(k,(owner.value(),wake));
            self.modes=Ghost(self.modes@.insert(k,wake));
            result=Some(Detached{ptr,owner:Tracked(owner),wake,receipt:Tracked(token)});
        }
        result
    }

    // The receipt outlives the slot operation. Invoking the callback or
    // returning the Waker can be separated from acknowledging completion.
    fn begin(&self,d:Detached<W>)->(out:(W,bool,Tracked<Receipt<W>>))
        requires self.valid(),self.owns(&d),
        ensures out.2@==d.receipt@,out.2@.value()==(out.0,out.1),
            out.0==self.values@[out.2@.key() as int],self.phase(out.2@.key())==Observer::Detached(out.1),
    {
        proof {d.receipt.borrow().agree(self.pending.borrow());}
        (d.ptr.into_inner(d.owner),d.wake,d.receipt)
    }

    fn complete(&mut self,Tracked(token):Tracked<Receipt<W>>)
        requires old(self).valid(),old(self).pending@.id()==token.id(),
        ensures final(self).valid(),final(self).pending@.id()==old(self).pending@.id(),
            final(self).slot==old(self).slot,final(self).owner==old(self).owner,
            final(self).values==old(self).values,
            finish()(old(self).phase(token.key()),final(self).phase(token.key())),
            forall|k:nat| k!=token.key() ==> #[trigger] final(self).phase(k)==old(self).phase(k),
    {
        proof {token.agree(self.pending.borrow());
            self.pending.borrow_mut().delete_points_to(token);}
    }
}
}

verus! {
proof fn distinct_receipts<W>(tracked a:&mut Receipt<W>,tracked b:&Receipt<W>)
    requires old(a).id()==b.id(),
    ensures old(a)@==final(a)@,old(a).id()==final(a).id(),old(a).key()!=b.key(),
{
    a.disjoint(b);
}

// Callback zero registers a successor before returning. Replacing the
// successor detaches another callback, which finishes first. Neither
// acknowledgement can clear the latest slot.
fn overlapping<W>(a:W,b:W,c:W,wake:bool)->(out:(W,W,W))
    ensures out==(a,b,c),
{
    let mut h=History::<W>::new();
    let none=h.exchange(Some(a),false);
    assert(none.is_none());
    let first=h.exchange(None,wake).unwrap();
    let (one,action,receipt)=h.begin(first);
    assert(action==wake);
    let none=h.exchange(Some(b),false);
    assert(none.is_none());
    let second=h.exchange(Some(c),false).unwrap();
    let (two,action,later)=h.begin(second);
    assert(!action);
    h.complete(later);
    assert(h.phase(0)==Observer::Detached(wake));
    assert(h.phase(1)==Observer::Finished(false));
    h.complete(receipt);
    assert(h.phase(0)==Observer::Finished(wake));
    let third=h.exchange(None,true).unwrap();
    let (three,action,last)=h.begin(third);
    assert(action);
    h.complete(last);
    assert(h.phase(2)==Observer::Finished(true));
    assert(h.slot.is_none());
    (one,two,three)
}
}

macro_rules! check_finish {
    (#[inline] fn finish_one<T,R>($x:ident:T,$u:ident:bool,
        $guard:ident:impl FnOnce(T)->R,$run:ident:impl FnOnce(T)->R)->R $body:block) => {
        verus! {
            fn finish_one<T,R,A:Fn(T)->R,B:Fn(T)->R>($x:T,$u:bool,$guard:A,$run:B)->(out:R)
                requires if $u {$guard.requires(($x,))} else {$run.requires(($x,))},
                ensures if $u {$guard.ensures(($x,),out)} else {$run.ensures(($x,),out)},
            $body
        }
    }
}
finish_steps!(check_finish);

verus! {
// Model normal return or a caught panic with an optional failure.
// The adapter's isolation guarantee is an explicit premise. Returning
// a detached handle via take bypasses this operation.
fn finish_detached<W,F,A:Fn((W,bool))->Option<F>,B:Fn((W,bool))->Option<F>>(
    s:&mut History<W>,d:Detached<W>,unwinding:bool,guarded:A,ordinary:B)
    ->(out:Option<F>)
    requires old(s).valid(),old(s).owns(&d),
        if unwinding {guarded.requires((d.receipt@.value(),))}
        else {ordinary.requires((d.receipt@.value(),))},
        forall|r:Option<F>| #[trigger] guarded.ensures((d.receipt@.value(),),r) ==> r.is_none(),
    ensures final(s).valid(),final(s).slot==old(s).slot,final(s).owner==old(s).owner,
        finish()(old(s).phase(d.receipt@.key()),final(s).phase(d.receipt@.key())),
        if unwinding {out.is_none() && guarded.ensures((d.receipt@.value(),),out)}
        else {ordinary.ensures((d.receipt@.value(),),out)},
{
    let (observer,wake,receipt)=s.begin(d);
    let result=finish_one((observer,wake),unwinding,guarded,ordinary);
    s.complete(receipt);
    result
}
}
