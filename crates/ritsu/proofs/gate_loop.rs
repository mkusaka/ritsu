include!("submission.rs");
use vstd::atomic_ghost::*;
use vstd::resource::map::{GhostMapAuth,GhostPersistentPointsTo};
use vstd::resource::Loc;

verus! {
pub tracked struct Record {
    tracked seen:GhostMapAuth<u8,History>,
    tracked latest:GhostPersistentPointsTo<u8,History>,
    ghost history:History,
}
pub closed spec fn consistent(g:Record,id:Ghost<Loc>,phase:u8)->bool {
            &&& g.seen.id()==id@
            &&& g.latest.id()==id@
            &&& g.latest.key()==phase
            &&& g.latest.value()==g.history
            &&& g.history.phase==phase
            &&& valid(g.history)
            &&& forall|k:u8| #[trigger] g.seen@.contains_key(k) ==> {
                &&& k<=phase
                &&& g.seen@[k].starts<=g.history.starts
                &&& g.seen@[k].cancellations<=g.history.cancellations
                &&& g.seen@[k].losses<=g.history.losses
                &&& g.seen@[k].finishes<=g.history.finishes
            }
}
struct_with_invariants! {
    struct Gate {
        id:Ghost<Loc>,
        state:AtomicU8<_,Record,_>,
    }
    spec fn wf(self)->bool {
        invariant on state with (id) is (phase:u8, g:Record) {
            consistent(g,id,phase)
        }
    }
}
impl Gate {
    fn new()->(out:Self)
        ensures out.wf(),
    {
        let tracked (mut seen,_)=GhostMapAuth::new(Map::<u8,History>::empty());
        let ghost history=History{phase:0,starts:0,cancellations:0,finishes:0,losses:0};
        let tracked latest=seen.insert(0,history).persist();
        let id=Ghost(seen.id());
        let tracked g=Record{seen,latest,history};
        let state=AtomicU8::new(Ghost(id),0,Tracked(g));
        Gate{id,state}
    }
}
}

macro_rules! checked_loop {
    (fn apply(&$this:ident,$action:ident:Action)->bool {
        let mut $phase:ident=$reader:ident.state.load(LOAD);
        while let Some($next:ident)=transition($expected:ident,$a:ident) {
            let $attempt:ident=$cas:ident.state.compare_exchange($old:ident,$new:ident,SUCCESS,FAILURE);
            if retry_phase(&mut $p:ident,$result:ident) {
                return true;
            }
        }
        false
    }) => {
        verus! {
            impl Gate {
                fn apply(&$this,$action:Action)->(out:(bool,Tracked<GhostPersistentPointsTo<u8,History>>,Ghost<History>))
                    requires $this.wf(),
                    ensures ({
                        let before=out.2@;
                        let point=out.1@;
                        &&& point.id()==$this.id@
                        &&& valid(before) && valid(point.value())
                        &&& point.key()==point.value().phase
                        &&& out.0==decide(before.phase,$action).is_some()
                        &&& point.value()==advance(before,$action)
                        &&& (out.0 && $action==Action::Start ==> point.value().cancellations==0)
                        &&& (out.0 && $action==Action::Cancel ==> point.value().starts==0)
                    }),
                {
                    let tracked mut lower;
                    let mut $phase=atomic_with_ghost!(&$reader.state => load();
                        ghost g => { lower=g.latest.duplicate(); }
                    );
                    loop
                        invariant $this.wf(),lower.id()==$this.id@,lower.key()==$phase,$phase<=4,
                            lower.value().phase==$phase, valid(lower.value()),
                        decreases 4int-$phase,
                    {
                        let $next=match transition($expected,$a) {
                            Some(n)=>n,
                            None=>{assert(decide($phase,$action).is_none()); let ghost prev=lower.value(); return (false,Tracked(lower),Ghost(prev));},
                        };
                        let ghost mut observed=lower.value();
                        let $attempt=atomic_with_ghost!(&$cas.state => compare_exchange($old,$new);
                            update was -> now;
                            ghost g => {
                                lower.agree(&g.seen);
                                assert($phase<=was);
                                if was==$old {
                                    observed=g.history;
                                    preserve(g.history,$action);
                                    let ghost h=g.history;
                                    g.history=advance(g.history,$action);
                                    assert(h.starts<=g.history.starts && h.cancellations<=g.history.cancellations);
                                    assert(h.losses<=g.history.losses && h.finishes<=g.history.finishes);
                                    g.latest=g.seen.insert(now,g.history).persist();
                                }
                                lower=g.latest.duplicate();
                            }
                        );
                        if retry_phase(&mut $p,$result) {
                            return (true,Tracked(lower),Ghost(observed));
                        }
                    }
                }
            }
        }
    };
}
gate_loop!(checked_loop);

verus! {
// Arbitrary interference can occur between obtaining and comparing
// these certificates. A terminal loss cannot erase a prior decision.
fn compare(gate:&Gate,Tracked(a):Tracked<&GhostPersistentPointsTo<u8,History>>,
    Tracked(b):Tracked<&GhostPersistentPointsTo<u8,History>>)
    requires gate.wf(), a.id()==gate.id@, b.id()==gate.id@,
    ensures a.value().starts + b.value().cancellations <= 1,
        a.value().finishes + b.value().losses <= 1,
{
    let _=atomic_with_ghost!(&gate.state => load();
        ghost g => {
            a.agree(&g.seen);
            b.agree(&g.seen);
            assert(g.seen@.contains_key(a.key()) && g.seen@.contains_key(b.key()));
            assert(a.value().starts + b.value().cancellations <= 1);
            assert(a.value().finishes + b.value().losses <= 1);
        }
    );
}
}

verus! {
// The only contender before publication is cancellation. After Start,
// the exclusive owner freezes the SQ. Gate loss alone cannot
// discharge the payload. The model returns its right on every miss.
fn start_or_return<const N:usize>(gate:&Gate,owner:FlightRight<[u8;N]>,
    v:[u8;N],epoch:u64,n:usize,i:usize,pending:usize,offset:u64,write:bool,image:[u8;N],changed:usize,
    armed:bool,events:Vec<(u64,i32)>)
    ->(out:(bool,Result<[u8;N],FlightRight<[u8;N]>>))
    requires gate.wf(),0<N<=i32::MAX,holds(owner,v),size_of::<[u8;N]>()==N,
        epoch<u64::MAX/256,i<n<=256,offset<=i64::MAX,changed<=N,
        forall|j:int| changed<=j<N ==> #[trigger] image[j]==v[j],
    ensures out.1.is_ok() <==> (!out.0 || i>=consumed_prefix_spec(n,pending) || terminal(events@,(epoch*256+i) as u64,pending,armed)),
        match out.1 {
            Ok(bytes)=>bytes==(if !out.0 || i>=consumed_prefix_spec(n,pending) || write {v} else {image}),
            Err(r)=>out.0 && r.data==owner.data && holds(r,if write {v} else {image}),
        },
{
    let (started,Tracked(start),_)=gate.apply(Action::Start);
    if !started {
        return (false,Ok(release_payload(owner,Ghost(v))));
    }
    let (cancelled,Tracked(cancel),_)=gate.apply(Action::Cancel);
    compare(gate,Tracked(&start),Tracked(&cancel));
    assert(!cancelled);
    let stage=submit_region(owner,Ghost(v),epoch,n,i,pending,offset,write,armed,events,image,changed);
    let action=if stage.is_ok() {Action::Finish} else {Action::Lose};
    let (_,Tracked(end),_)=gate.apply(action);
    compare(gate,Tracked(&start),Tracked(&end));
    (true,stage)
}
}
