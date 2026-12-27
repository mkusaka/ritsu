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
                &&& final(self).pending@@==old(self).pending@@.insert(k,d.receipt@.value())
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
            final(self).pending@@==old(self).pending@@.remove(token.key()),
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

include!("../../ritsu/proofs/shared/finish.rs");

verus! {
// Model normal return or a caught panic with an optional failure.
// The adapter's isolation guarantee is an explicit premise. Returning
// a detached handle via take bypasses this operation.
fn finish_detached<W,F,A:FnOnce((W,bool))->Option<F>,B:FnOnce((W,bool))->Option<F>>(
    s:&mut History<W>,d:Detached<W>,unwinding:bool,guarded:A,ordinary:B)
    ->(out:Option<F>)
    requires old(s).valid(),old(s).owns(&d),
        if unwinding {guarded.requires((d.receipt@.value(),))}
        else {ordinary.requires((d.receipt@.value(),))},
        forall|r:Option<F>| #[trigger] guarded.ensures((d.receipt@.value(),),r) ==> r.is_none(),
    ensures final(s).valid(),final(s).slot==old(s).slot,final(s).owner==old(s).owner,
        finish()(old(s).phase(d.receipt@.key()),final(s).phase(d.receipt@.key())),
        final(s).pending@@==old(s).pending@@.remove(d.receipt@.key()),
        recording()(old(s).label(Input::Idle),final(s).label(Input::Acknowledge(d.receipt@.key()))),
        if unwinding {out.is_none() && guarded.ensures((d.receipt@.value(),),out)}
        else {ordinary.ensures((d.receipt@.value(),),out)},
{
    let (observer,wake,receipt)=s.begin(d);
    let result=finish_one((observer,wake),unwinding,guarded,ordinary);
    s.acknowledge(receipt);
    result
}
}

// One execution records every generation. The input label names the
// operation, independent of which registration happens to be current.
verus! {
enum Input { Register, Take, Wake, Acknowledge(nat), Idle }
struct Cut<W> { history:History<W>, input:Input }

spec fn swaps(i:Input)->bool {
    i==Input::Register || i==Input::Take || i==Input::Wake
}
spec fn after(p:Observer,i:Input,k:nat)->Observer {
    match p {
        Observer::Stored if swaps(i)=>Observer::Detached(i==Input::Wake),
        Observer::Detached(w) if i==Input::Acknowledge(k)=>Observer::Finished(w),
        _=>p,
    }
}

spec fn recording<W>()->ActionPred<Cut<W>> {
    |s:Cut<W>,t:Cut<W>| {
        let h=s.history;
        let n=t.history;
        &&& h.valid() && n.valid() && h.pending@.id()==n.pending@.id()
        &&& n.values@.len()==h.values@.len()+if t.input==Input::Register {1nat}else{0nat}
        &&& match t.input {
            Input::Register=>n.slot.is_some() && n.phase(h.values@.len())==Observer::Stored,
            Input::Take | Input::Wake=>n.slot.is_none(),
            Input::Acknowledge(id)=>h.pending@@.contains_key(id) && n.slot==h.slot && n.owner==h.owner,
            Input::Idle=>n==h,
        }
        &&& forall|k:nat| k<h.values@.len() ==> {
            &&& #[trigger] n.phase(k)==after(h.phase(k),t.input,k)
            &&& n.values@[k as int]==h.values@[k as int]
        }
    }
}

impl<W> History<W> {
    spec fn label(self,input:Input)->Cut<W> {Cut{history:self,input}}

    fn update(&mut self,replacement:Option<W>,wake:bool)->(out:Option<Detached<W>>)
        requires old(self).valid(),wake ==> replacement.is_none(),
        ensures recording()(old(self).label(Input::Idle),final(self).label(
                if wake {Input::Wake} else if replacement.is_some() {Input::Register} else {Input::Take})),
            out.is_some()==old(self).slot.is_some(),
            if let Some(d)=out {
                &&& final(self).pending@@==old(self).pending@@.insert(d.receipt@.key(),d.receipt@.value())
                &&& final(self).owns(&d)
                &&& d.receipt@.key()+1==old(self).values@.len()
                &&& d.receipt@.value()==(old(self).values@.last(),wake)
            } else {final(self).pending@@==old(self).pending@@},
            replacement.is_some() ==> final(self).phase(old(self).values@.len())==Observer::Stored
                && final(self).values@.last()==replacement.unwrap(),
    {
        let out=self.exchange(replacement,wake);
        proof {
            assert forall|k:nat| k<old(self).values@.len() implies
                #[trigger] self.values@[k as int]==old(self).values@[k as int] by {}
        }
        out
    }

    fn acknowledge(&mut self,Tracked(r):Tracked<Receipt<W>>)
        requires old(self).valid(),old(self).pending@.id()==r.id(),
        ensures recording()(old(self).label(Input::Idle),final(self).label(Input::Acknowledge(r.key()))),
            final(self).slot==old(self).slot,final(self).owner==old(self).owner,
            final(self).pending@.id()==old(self).pending@.id(),
            finish()(old(self).phase(r.key()),final(self).phase(r.key())),
            final(self).pending@@==old(self).pending@@.remove(r.key()),
            final(self).phase(r.key())==Observer::Finished(r.value().1),
            r.key()<final(self).values@.len(),final(self).values@[r.key() as int]==r.value().0,
    {
        proof {
            r.agree(self.pending.borrow());
            assert(self.pending@@.contains_key(r.key()));
        }
        self.complete(Tracked(r));
    }
}
}

verus! {
spec fn known<W>(s:Cut<W>,k:nat,w:W)->bool {
    s.history.valid() && k<s.history.values@.len() && s.history.values@[k as int]==w
}
spec fn installed<W>(k:nat,w:W)->StatePred<Cut<W>> {
    |s:Cut<W>|known(s,k,w) && s.history.phase(k)==Observer::Stored
}
spec fn claimed<W>(k:nat,w:W,must_wake:bool)->StatePred<Cut<W>> {
    |s:Cut<W>|known(s,k,w) && detached(must_wake)(s.history.phase(k))
}
spec fn settled<W>(k:nat,w:W,must_wake:bool)->StatePred<Cut<W>> {
    |s:Cut<W>|known(s,k,w) && finished(must_wake)(s.history.phase(k))
}
spec fn slot_input<W>()->ActionPred<Cut<W>> {
    |s:Cut<W>,t:Cut<W>|s.history.slot.is_some() && swaps(t.input)
}
spec fn receipt_input<W>(k:nat)->ActionPred<Cut<W>> {
    |s:Cut<W>,t:Cut<W>|s.history.pending@@.contains_key(k) && t.input==Input::Acknowledge(k)
}

proof fn generation_progress<W>(model:TempPred<Cut<W>>,k:nat,w:W,must_wake:bool)
    requires model.entails(always(lift_action(recording()))),
        model.entails(weak_fairness(slot_input())),
        model.entails(weak_fairness(receipt_input(k))),
        must_wake ==> model.entails(always(lift_action(|s:Cut<W>,t:Cut<W>|
            installed(k,w)(s) && swaps(t.input) ==> t.input==Input::Wake))),
    ensures model.entails(lift_state(installed(k,w)).leads_to(always(lift_state(settled(k,w,must_wake))))),
        model.entails(lift_state(claimed(k,w,must_wake)).leads_to(always(lift_state(settled(k,w,must_wake))))),
{
    let stored=installed(k,w);
    let due=claimed(k,w,must_wake);
    let done=settled(k,w,must_wake);
    let policy=|s:Cut<W>,t:Cut<W>|stored(s) && swaps(t.input) ==> t.input==Input::Wake;
    let legal=|s:Cut<W>,t:Cut<W>|recording()(s,t) && (!must_wake || policy(s,t));
    if must_wake {
        always_and_equality(lift_action(recording()),lift_action(policy));
        assert(lift_action(legal)==lift_action(recording()).and(lift_action(policy))) by {
            assert forall|e:Execution<Cut<W>>| #[trigger] lift_action(legal).satisfied_by(e)
                ==lift_action(recording()).and(lift_action(policy)).satisfied_by(e) by {}
            temp_pred_equality(lift_action(legal),lift_action(recording()).and(lift_action(policy)));
        }
        assert(model.entails(always(lift_action(policy))));
        entails_and(model,always(lift_action(recording())),always(lift_action(policy)));
        assert(model.entails(always(lift_action(legal))));
    } else {
        assert(legal =~= recording());
    }
    assert forall|s:Cut<W>| #[trigger] stored(s) implies enabled(slot_input())(s) by {
        if s.history.valid() {
            assert(s.history.slot.is_some());
            assert(slot_input()(s,Cut{input:Input::Wake,..s}));
        }
    }
    assert forall|s:Cut<W>| #[trigger] due(s) implies enabled(receipt_input(k))(s) by {
        assert(receipt_input(k)(s,Cut{input:Input::Acknowledge(k),..s}));
    }
    assert forall|s:Cut<W>,t:Cut<W>| #[trigger] legal(s,t) implies {
        &&& stored(s) ==> stored(t) || due(t)
        &&& stored(s) && slot_input()(s,t) ==> due(t)
        &&& due(s) ==> due(t) || done(t)
        &&& due(s) && receipt_input(k)(s,t) ==> done(t)
        &&& done(s) ==> done(t)
    } by {
        if known(s,k,w) {assert(t.history.phase(k)==after(s.history.phase(k),t.input,k));}
    }
    wf1(model,legal,slot_input(),stored,due);
    wf1(model,legal,receipt_input(k),due,done);
    leads_to_stable(model,lift_action(legal),lift_state(due),lift_state(done));
    leads_to_trans(model,lift_state(stored),lift_state(due),always(lift_state(done)));
}
}


// Public take transfers the observer back to the caller. Acknowledging
// that transfer does not require the caller to wake or drop it.
verus! {
fn take_cut<W>(h:&mut History<W>)->(out:(Option<W>,Ghost<History<W>>))
    requires old(h).valid(),
    ensures recording()(old(h).label(Input::Idle),out.1@.label(Input::Take)),
        final(h).valid(),final(h).slot.is_none(),final(h).pending@@==old(h).pending@@,out.0.is_some()==old(h).slot.is_some(),
        if let Some(w)=out.0 {
            let k=(old(h).values@.len()-1) as nat;
            &&& w==old(h).values@.last()
            &&& recording()(out.1@.label(Input::Take),final(h).label(Input::Acknowledge(k)))
            &&& final(h).phase(k)==Observer::Finished(false)
        } else {*final(h)==out.1@},
{
    let prior=h.update(None,false);
    let ghost detached=*h;
    match prior {
        Some(d)=>{
            let (w,_,receipt)=h.begin(d);
            let ghost id=receipt@.key();
            assert(!old(h).modes@.contains_key(id));
            assert(!old(h).pending@@.contains_key(id));
            h.acknowledge(receipt);
            assert(h.pending@@ =~= old(h).pending@@);
            (Some(w),Ghost(detached))
        },
        None=>(None,Ghost(detached)),
    }
}
}

verus! {
// Exclusive destruction cannot race a borrowed slot operation. If an
// observer is still stored, retirement uses a non-waking receipt and
// the same guarded/ordinary destructor selector as a replacement.
fn final_retirement<W,F,A:FnOnce((W,bool))->Option<F>,B:FnOnce((W,bool))->Option<F>>(
    h:&mut History<W>,unwinding:bool,guarded:A,ordinary:B)
    ->(out:Option<F>)
    requires old(h).valid(),old(h).pending@@.is_empty(),
        forall|w:W| #[trigger] guarded.requires(((w,false),)),
        forall|w:W| #[trigger] ordinary.requires(((w,false),)),
        forall|w:W,r:Option<F>| #[trigger] guarded.ensures(((w,false),),r) ==> r.is_none(),
    ensures final(h).valid(),final(h).slot.is_none(),final(h).owner@.is_none(),
        final(h).pending@@.is_empty(),final(h).values@.len()==old(h).values@.len(),
        forall|i:nat| i<old(h).values@.len() ==>
            #[trigger] final(h).phase(i)==if old(h).phase(i)==Observer::Stored {
                Observer::Finished(false)
            } else {old(h).phase(i)},
        if old(h).slot.is_some() {
            let value=(old(h).values@.last(),false);
            if unwinding {out.is_none() && guarded.ensures((value,),out)}
            else {ordinary.ensures((value,),out)}
        } else {out.is_none()},
{
    let detached=h.update(None,false);
    let ghost middle=*h;
    match detached {
        Some(d)=>{
            let ghost k=d.receipt@.key();
            let result=finish_detached(h,d,unwinding,guarded,ordinary);
            assert(h.pending@@ =~= Map::<nat,(W,bool)>::empty());
            assert forall|i:nat| i<old(h).values@.len() implies
                #[trigger] h.phase(i)==if old(h).phase(i)==Observer::Stored {
                    Observer::Finished(false)
                } else {old(h).phase(i)} by {
                assert(middle.phase(i)==after(old(h).phase(i),Input::Take,i));
                if i!=k {assert(old(h).modes@.contains_key(i));}
            }
            result
        }
        None=>{
            assert forall|i:nat| i<old(h).values@.len() implies
                #[trigger] h.phase(i)==old(h).phase(i) by {
                assert(old(h).modes@.contains_key(i));
            }
            None
        }
    }
}

// A caller can run its own fallible callback after take. Failure belongs
// to that call. Earlier detached generation receipts remain outstanding.
fn adopted<W,F,A:Fn(W)->Option<F>,D:Fn(F)>(
    h:&mut History<W>,run:A,dispose:D)->(out:Ghost<Option<F>>)
    requires old(h).valid(),
        forall|w:W| #[trigger] run.requires((w,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures final(h).valid(),final(h).slot.is_none(),final(h).pending@@==old(h).pending@@,
        if old(h).slot.is_some() {run.ensures((old(h).values@.last(),),out@)}
            else {out@.is_none()},
        if let Some(f)=out@ {dispose.ensures((f,),())} else {true},
{
    let (owned,_)=take_cut(h);
    if let Some(value)=owned {
        let failure=run(value);
        let ghost captured=failure;
        if let Some(f)=failure {dispose(f);}
        Ghost(captured)
    } else {Ghost(None)}
}
}

verus! {
// Complete a register or wake with no intervening operation in this
// history. Earlier detached callbacks may still be in flight. The
// returned middle cut witnesses exactly when the slot lock is released.
fn service_slot<W,F,A:FnOnce((W,bool))->Option<F>,B:FnOnce((W,bool))->Option<F>>(
    h:&mut History<W>,next:Option<W>,unwinding:bool,guarded:A,ordinary:B)
    ->(out:(Option<F>,Ghost<History<W>>))
    requires old(h).valid(),
        forall|v:(W,bool)| #[trigger] guarded.requires((v,)),
        forall|v:(W,bool)| #[trigger] ordinary.requires((v,)),
        forall|v:(W,bool),f:Option<F>| #[trigger] guarded.ensures((v,),f) ==> f.is_none(),
    ensures final(h).valid(),final(h).pending@@==old(h).pending@@,
        final(h).slot.is_some()==next.is_some(),
        if let Some(w)=next {
            &&& final(h).owner@.unwrap().value()==w
            &&& final(h).phase(old(h).values@.len())==Observer::Stored
        } else {final(h).owner@.is_none()},
        ({
            let event=if next.is_some() {Input::Register} else {Input::Wake};
            let mid=out.1@;
            &&& recording()(old(h).label(Input::Idle),mid.label(event))
            &&& if old(h).slot.is_some() {
                let k=(old(h).values@.len()-1) as nat;
                let v=(old(h).values@.last(),next.is_none());
                &&& recording()(mid.label(event),final(h).label(Input::Acknowledge(k)))
                &&& final(h).phase(k)==Observer::Finished(next.is_none())
                &&& if unwinding {out.0.is_none() && guarded.ensures((v,),out.0)}
                    else {ordinary.ensures((v,),out.0)}
            } else {*final(h)==mid && out.0.is_none()}
        }),
{
    let wake=next.is_none();
    let detached=h.update(next,wake);
    let ghost mid=*h;
    if let Some(d)=detached {
        let ghost k=d.receipt@.key();
        assert(!old(h).modes@.contains_key(k));
        assert(!old(h).pending@@.contains_key(k));
        let result=finish_detached(h,d,unwinding,guarded,ordinary);
        assert(h.pending@@ =~= old(h).pending@@);
        (result,Ghost(mid))
    } else {(None,Ghost(mid))}
}
}

verus! {
// A callback can reenter the same slot, including replacing a successor
// and then failing. Hand it the entire authoritative history, but keep
// the linear receipt outside the adapter. A valid return from the same
// authority suffices, with no assumption that the slot stayed unchanged.
type Reentry<W>=(History<W>,(W,bool));
type Outcome<W,F>=(History<W>,Option<F>);

fn reentrant_finish<W,F,A:FnOnce(Reentry<W>)->Outcome<W,F>,B:FnOnce(Reentry<W>)->Outcome<W,F>>(
    h:History<W>,d:Detached<W>,unwinding:bool,guarded:A,ordinary:B)
    ->(out:(History<W>,Option<F>,Ghost<History<W>>))
    requires h.valid(),h.owns(&d),
        if unwinding {guarded.requires(((h,d.receipt@.value()),))}
        else {ordinary.requires(((h,d.receipt@.value()),))},
        forall|o:Outcome<W,F>| #[trigger] guarded.ensures(((h,d.receipt@.value()),),o) ==>
            o.0.valid() && o.0.pending@.id()==h.pending@.id() && o.1.is_none(),
        forall|o:Outcome<W,F>| #[trigger] ordinary.ensures(((h,d.receipt@.value()),),o) ==>
            o.0.valid() && o.0.pending@.id()==h.pending@.id(),
    ensures out.0.valid(),out.2@.valid(),
        out.0.owner==out.2@.owner,out.0.slot==out.2@.slot,
        out.0.pending@@==out.2@.pending@@.remove(d.receipt@.key()),
        out.0.phase(d.receipt@.key())==Observer::Finished(d.wake),
        out.0.values@[d.receipt@.key() as int]==d.owner@.value(),
        recording()(out.2@.label(Input::Idle),out.0.label(Input::Acknowledge(d.receipt@.key()))),
        if unwinding {out.1.is_none() && guarded.ensures(((h,d.receipt@.value()),),(out.2@,out.1))}
            else {ordinary.ensures(((h,d.receipt@.value()),),(out.2@,out.1))},
{
    let (observer,wake,token)=h.begin(d);
    let (mut current,failure)=finish_one((h,(observer,wake)),unwinding,guarded,ordinary);
    let ghost returned=current;
    current.acknowledge(token);
    (current,failure,Ghost(returned))
}
}
