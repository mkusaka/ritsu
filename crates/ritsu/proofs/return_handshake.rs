// Publishers return credits without the inbox lock. A full worker marks
// parked_full, drains once more and parks if it is still full.
//
// Proved for any number of publishers and every interleaving of their
// atomic steps with one serial inbox holder:
// - live always equals the credits still held plus those not yet drained,
//   so drain never subtracts too much and no credit is counted twice
// - if can_scan returns false, a credit returned later either belongs to a
//   publisher whose swap is still due and will ask for a wake, or some
//   publisher has already asked for one since this registration
//
// Assumed: sequential consistency. irc11/worker_returns.rs checks the
// orderings for one publisher. Also assumed: the inbox mutex, that each accepted reservation is dropped
// once, and that Reservation::drop delivers a requested wake.
include!("returns.rs");
use vstd::atomic::*;
use vstd::invariant::*;
use vstd::resource::ghost_var::*;
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
use vstd::resource::Loc;
include!("../src/runtime/return_handshake.rs");

verus! {
#[derive(PartialEq,Eq)]
enum Stage {
    Active,
    // parked_full is set and the last drain is not finished.
    Registered,
    // The last drain found no credit after registration.
    Full,
}
ghost struct Inbox {live:nat,stage:Stage}

tracked struct Shared {
    pending:PermissionUsize,
    parked:PermissionBool,
    // Reservations whose credit is not yet in pending.
    held:GhostMapAuth<nat,()>,
    // Publishers between their increment and their swap.
    due:GhostMapAuth<nat,()>,
    issued:Ghost<nat>,
    accepted:Ghost<nat>,
    inbox:GhostVarAuth<Inbox>,
    // How often publish returned true since the last registration.
    asked:Ghost<nat>,
}
ghost struct Ids {pending:AtomicCellId,parked:AtomicCellId,held:Loc,due:Loc,inbox:Loc}
struct Protocol;
impl InvariantPredicate<Ids,Shared> for Protocol {
    closed spec fn inv(k:Ids,s:Shared)->bool {
        &&& s.pending.id()==k.pending && s.parked.id()==k.parked
        &&& s.held.id()==k.held && s.due.id()==k.due && s.inbox.id()==k.inbox
        &&& forall|i:nat| #[trigger] s.due@.contains_key(i) ==> i<s.issued@
        &&& forall|i:nat| #[trigger] s.held@.contains_key(i) ==> i<s.accepted@
        &&& s.inbox@.live==s.held@.dom().len()+s.pending.value()
        &&& s.inbox@.live<=usize::MAX
        &&& s.inbox@.stage!=Stage::Active ==> s.parked.value() || s.asked@>0
        &&& s.inbox@.stage==Stage::Full && s.pending.value()>0 ==>
            s.asked@>0 || !s.due@.dom().is_empty()
    }
}

struct Returns {
    pending:PAtomicUsize,
    parked_full:PAtomicBool,
    shared:Tracked<AtomicInvariant<Ids,Shared,Protocol>>,
}
impl Returns {
    spec fn wf(&self)->bool {
        self.shared@.constant().pending==self.pending.id()
            && self.shared@.constant().parked==self.parked_full.id()
    }
    spec fn owns(&self,inbox:GhostVar<Inbox>,live:usize)->bool {
        inbox.id()==self.shared@.constant().inbox && inbox@.live==live
    }
}
}

verus! {
enum Ordering {Acquire,Release,AcqRel}

// What a publisher owns: first its credit, then the duty to swap.
tracked struct Publisher {
    credit:Option<GhostPointsTo<nat,()>>,
    due:Option<GhostPointsTo<nat,()>>,
}
impl Returns {
    fn add(&self,one:usize,order:Ordering,Tracked(p):Tracked<&mut Publisher>)
        requires self.wf(),one==1,order==Ordering::Release,
            old(p).credit.is_some(),old(p).credit.unwrap().id()==self.shared@.constant().held,
        ensures final(p).credit.is_none(),final(p).due.is_some(),
            final(p).due.unwrap().id()==self.shared@.constant().due,
    {
        open_atomic_invariant!(self.shared.borrow() => s => {
            self.pending.fetch_add_wrapping(Tracked(&mut s.pending),one);
            proof {
                let tracked credit=p.credit.tracked_take();
                credit.agree(&s.held);
                assert(s.held@.dom().contains(credit.key()));
                let before=s.held@.dom();
                s.held.delete_points_to(credit);
                assert(s.held@.dom() =~= before.remove(credit.key()));
                let id=s.issued@;
                p.due=Some(s.due.insert(id,()));
                s.issued@=id+1;
                assert(s.due@.dom().contains(id));
            }
        });
    }
    fn ask(&self,flag:bool,order:Ordering,Tracked(p):Tracked<&mut Publisher>)->(asked:bool)
        requires self.wf(),!flag,order==Ordering::AcqRel,
            old(p).due.is_some(),old(p).due.unwrap().id()==self.shared@.constant().due,
        ensures final(p).due.is_none(),final(p).credit==old(p).credit,
    {
        let asked;
        open_atomic_invariant!(self.shared.borrow() => s => {
            asked=self.parked_full.swap(Tracked(&mut s.parked),flag);
            proof {
                s.due.delete_points_to(p.due.tracked_take());
                if asked {s.asked@=s.asked@+1;}
            }
        });
        asked
    }

    spec fn drained(stage:Stage)->Stage {if stage==Stage::Registered {Stage::Full} else {stage}}
    fn look(&self,order:Ordering,Tracked(inbox):Tracked<&mut GhostVar<Inbox>>)->(seen:usize)
        requires self.wf(),order==Ordering::Acquire,old(inbox).id()==self.shared@.constant().inbox,
        ensures final(inbox).id()==old(inbox).id(),final(inbox)@.live==old(inbox)@.live,
            final(inbox)@.stage==if seen==0 {Self::drained(old(inbox)@.stage)} else {old(inbox)@.stage},
    {
        let seen;
        open_atomic_invariant!(self.shared.borrow() => s => {
            seen=self.pending.load(Tracked(&s.pending));
            proof {
                s.inbox.agree(inbox);
                if seen==0 {s.inbox.update(inbox,Inbox{stage:Self::drained(inbox@.stage),..inbox@});}
            }
        });
        seen
    }
    fn collect(&self,zero:usize,order:Ordering,Tracked(inbox):Tracked<&mut GhostVar<Inbox>>)->(count:usize)
        requires self.wf(),zero==0,order==Ordering::Acquire,old(inbox).id()==self.shared@.constant().inbox,
        ensures final(inbox).id()==old(inbox).id(),count<=old(inbox)@.live,
            final(inbox)@==(Inbox{live:(old(inbox)@.live-count) as nat,stage:Self::drained(old(inbox)@.stage)}),
    {
        let count;
        open_atomic_invariant!(self.shared.borrow() => s => {
            count=self.pending.swap(Tracked(&mut s.pending),zero);
            proof {
                s.inbox.agree(inbox);
                s.inbox.update(inbox,Inbox{live:(inbox@.live-count) as nat,stage:Self::drained(inbox@.stage)});
            }
        });
        count
    }
    // True registers the worker. False cancels its registration.
    fn mark(&self,flag:bool,order:Ordering,Tracked(inbox):Tracked<&mut GhostVar<Inbox>>)
        requires self.wf(),order==(if flag {Ordering::AcqRel} else {Ordering::Release}),
            old(inbox).id()==self.shared@.constant().inbox,
        ensures final(inbox).id()==old(inbox).id(),final(inbox)@.live==old(inbox)@.live,
            final(inbox)@.stage==if flag {Stage::Registered} else {Stage::Active},
    {
        open_atomic_invariant!(self.shared.borrow() => s => {
            self.parked_full.swap(Tracked(&mut s.parked),flag);
            proof {
                s.inbox.agree(inbox);
                s.inbox.update(inbox,Inbox{stage:if flag {Stage::Registered} else {Stage::Active},..inbox@});
                if flag {s.asked@=0;}
            }
        });
    }
}
}

macro_rules! publisher_step {
    ([$r:ident,$p:ident],pending.fetch_add($v:literal,$o:expr)) => {
        verus_exec_expr!($r.add($v,$o,Tracked(&mut *$p)))
    };
    ([$r:ident,$p:ident],parked_full.swap($v:literal,$o:expr)) => {
        verus_exec_expr!($r.ask($v,$o,Tracked(&mut *$p)))
    };
}
macro_rules! worker_step {
    ([$r:ident,$i:ident],pending.load($o:expr)) => {
        verus_exec_expr!($r.look($o,Tracked(&mut *$i)))
    };
    ([$r:ident,$i:ident],pending.swap($v:literal,$o:expr)) => {
        verus_exec_expr!($r.collect($v,$o,Tracked(&mut *$i)))
    };
    ([$r:ident,$i:ident],parked_full.swap($v:literal,$o:expr)) => {
        verus_exec_expr!($r.mark($v,$o,Tracked(&mut *$i)))
    };
}

// The bodies are the production macros. Only the atomic steps are replaced.
verus! {
fn publish(r:&Returns,Tracked(p):Tracked<&mut Publisher>)->(asked:bool)
    requires r.wf(),old(p).credit.is_some(),old(p).credit.unwrap().id()==r.shared@.constant().held,
    ensures final(p).credit.is_none(),final(p).due.is_none(),
{
    publish_return!(publisher_step,[r,p])
}

fn drain(r:&Returns,live:&mut usize,Tracked(inbox):Tracked<&mut GhostVar<Inbox>>)
    requires r.wf(),r.owns(*old(inbox),*old(live)),
    ensures r.owns(*final(inbox),*final(live)),*final(live)<=*old(live),
        final(inbox)@.stage==Returns::drained(old(inbox)@.stage),
{
    drain_returns!(worker_step,[r,inbox],live);
}

fn can_scan(r:&Returns,live:&mut usize,cap:usize,Tracked(inbox):Tracked<&mut GhostVar<Inbox>>)
    ->(scan:bool)
    requires r.wf(),r.owns(*old(inbox),*old(live)),
    ensures r.owns(*final(inbox),*final(live)),*final(live)<=*old(live),
        scan==(*final(live)<cap),!scan ==> final(inbox)@.stage==Stage::Full,
{
    scan_returns!(worker_step,[r,inbox],live,cap,
        verus_exec_expr!(drain(r,live,Tracked(&mut *inbox))))
}
}

verus! {
impl Returns {
    fn new()->(out:(Self,Tracked<GhostVar<Inbox>>))
        ensures out.0.wf(),out.0.owns(out.1@,0),out.1@@.stage==Stage::Active,
    {
        let (pending,Tracked(count))=PAtomicUsize::new(0);
        let (parked_full,Tracked(flag))=PAtomicBool::new(false);
        let tracked (held,_)=GhostMapAuth::new(Map::<nat,()>::empty());
        let tracked (due,_)=GhostMapAuth::new(Map::<nat,()>::empty());
        let tracked (auth,inbox)=GhostVarAuth::new(Inbox{live:0,stage:Stage::Active});
        let ghost ids=Ids{pending:count.id(),parked:flag.id(),held:held.id(),due:due.id(),inbox:auth.id()};
        let tracked state=Shared{pending:count,parked:flag,held,due,
            issued:Ghost(0),accepted:Ghost(0),inbox:auth,asked:Ghost(0)};
        let tracked shared=AtomicInvariant::new(ids,state,0);
        (Returns{pending,parked_full,shared:Tracked(shared)},Tracked(inbox))
    }

    // Admission under the inbox lock. The reservation owns the credit.
    fn accept(&self,live:&mut usize,Tracked(inbox):Tracked<&mut GhostVar<Inbox>>)
        ->(credit:Tracked<GhostPointsTo<nat,()>>)
        requires self.wf(),self.owns(*old(inbox),*old(live)),*old(live)<usize::MAX,
        ensures self.owns(*final(inbox),*final(live)),*final(live)==*old(live)+1,
            credit@.id()==self.shared@.constant().held,final(inbox)@.stage==old(inbox)@.stage,
    {
        let tracked mut credit:Option<GhostPointsTo<nat,()>>=None;
        open_atomic_invariant!(self.shared.borrow() => s => {
            proof {
                s.inbox.agree(inbox);
                let id=s.accepted@;
                assert(!s.held@.contains_key(id));
                let before=s.held@.dom();
                credit=Some(s.held.insert(id,()));
                assert(s.held@.dom() =~= before.insert(id));
                s.accepted@=id+1;
                s.inbox.update(inbox,Inbox{live:inbox@.live+1,..inbox@});
            }
        });
        *live+=1;
        Tracked(credit.tracked_unwrap())
    }
}

// One credit through admission, a full scan and its return.
fn round_trip() {
    let (returns,Tracked(mut inbox))=Returns::new();
    let mut live=0usize;
    let Tracked(credit)=returns.accept(&mut live,Tracked(&mut inbox));
    let scan=can_scan(&returns,&mut live,1,Tracked(&mut inbox));
    assert(!scan ==> live==1);
    let tracked mut publisher=Publisher{credit:Some(credit),due:None};
    let _asked=publish(&returns,Tracked(&mut publisher));
}

// The worker has parked. While no wake was asked for, the flag stays set,
// so the next publisher to reach its swap asks for one.
proof fn next_publisher_asks(k:Ids,s:Shared)
    requires Protocol::inv(k,s),s.inbox@.stage==Stage::Full,s.asked@==0,
    ensures s.parked.value(),s.pending.value()>0 ==> !s.due@.dom().is_empty(),
{}

// Once every publisher has finished, no credit is left without a wake.
proof fn settled(k:Ids,s:Shared)
    requires Protocol::inv(k,s),s.inbox@.stage==Stage::Full,s.due@.dom().is_empty(),
    ensures s.pending.value()==0 || s.asked@>0,
{}
}
