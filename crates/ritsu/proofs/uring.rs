// The CAS decision is shared with the Linux file driver. A successful CAS
// linearizes one change. A failed CAS retries from the observed phase.
use vstd::prelude::*;
include!("../src/uring_transition.rs");

macro_rules! checked {
    ($action:item fn transition($b:ident: u8, $a:ident: Action) -> Option<u8> $body:block) => {
        verus! {
            $action
            spec fn decide($b:u8, $a:Action) -> Option<u8> $body
            fn transition($b:u8, $a:Action) -> (out:Option<u8>)
                ensures out == decide($b,$a),
                    out == Some(1u8) <==> ($b == 0 && $a == Action::Start),
                    out == Some(2u8) <==> ($b == 0 && $a == Action::Cancel),
                    out == Some(3u8) <==> (($b == 1 || $b == 2) && $a == Action::Finish),
                    out == Some(4u8) <==> ($b <= 2 && $a == Action::Lose),
                    out.is_some() ==> out.unwrap() > $b && out.unwrap() <= 4,
            $body
        }
    }
}
gate_transition!(checked);

verus! {
struct History {
    phase: u8,
    starts: nat,
    cancellations: nat,
    finishes: nat,
    losses: nat,
}

spec fn valid(h: History) -> bool {
    &&& h.phase <= 4
    &&& h.starts + h.cancellations <= 1
    &&& (h.phase == 0 ==> h.starts + h.cancellations == 0)
    &&& (h.phase == 3 ==> h.starts + h.cancellations == 1)
    &&& h.losses == (if h.phase == 4 { 1nat } else { 0nat })
    &&& (h.phase == 1 ==> h.starts == 1)
    &&& (h.phase == 2 ==> h.cancellations == 1)
    &&& h.finishes == (if h.phase == 3 { 1nat } else { 0nat })
}

spec fn advance(h: History, a: Action) -> History {
    match decide(h.phase, a) {
        None => h,
        Some(p) => History {
            phase: p,
            starts: h.starts + if a == Action::Start {1nat} else {0nat},
            cancellations: h.cancellations + if a == Action::Cancel {1nat} else {0nat},
            losses: h.losses + if a == Action::Lose {1nat} else {0nat},
            finishes: h.finishes + if a == Action::Finish {1nat} else {0nat},
        }
    }
}

proof fn initial()
    ensures valid(History{phase:0, starts:0, cancellations:0, finishes:0, losses:0}),
{}

proof fn preserve(h: History, a: Action)
    requires valid(h),
    ensures valid(advance(h,a)),
        h.starts == 1 ==> advance(h,a).cancellations == 0,
        h.cancellations == 1 ==> advance(h,a).starts == 0,
        h.finishes + h.losses == 1 ==> advance(h,a) == h,
        advance(h,a).finishes + advance(h,a).losses <= 1,
        advance(h,a).finishes > h.finishes ==> h.starts + h.cancellations == 1,
{}

proof fn owner_lost(h: History)
    requires valid(h), h.phase <= 2,
    ensures
        advance(h, Action::Lose).losses == 1,
        advance(h, Action::Lose).finishes == 0,
        advance(h, Action::Lose).starts == h.starts,
        advance(h, Action::Lose).cancellations == h.cancellations,
        forall |a: Action| advance(advance(h, Action::Lose), a) == advance(h, Action::Lose),
{}
}
fn main() {}

include!("../src/ring_steps.rs");
macro_rules! checked_claim {
    (fn claim_completion<T>($s:ident: &mut Option<T>, $e:ident: u64, $r:ident: u64) -> Option<T> $body:block) => {
        verus! {
            pub(crate) fn claim_completion<T>($s: &mut Option<T>, $e: u64, $r: u64) -> (out: Option<T>)
                ensures
                    $e == $r ==> out == *old($s) && final($s).is_none(),
                    $e != $r ==> out.is_none() && *final($s) == *old($s),
            $body
        }
    }
}
ring_steps!(checked_claim);
verus! {
// The kernel returns exactly one final CQE per unlinked, single-shot SQE.
// A cancellation racing a started request cannot release its bytes.
fn owned_cqe<T>(value: T, tag: u64, wrong: u64) -> (out: Option<T>)
    requires tag != wrong,
    ensures out == Some(value),
{
    let mut flight = Some(value);
    let phase = transition(0, Action::Start).unwrap();
    let cancelled = transition(phase, Action::Cancel);
    assert(cancelled.is_none());
    let rejected = claim_completion(&mut flight, tag, wrong);
    assert(rejected.is_none());
    let result = claim_completion(&mut flight, tag, tag);
    let duplicate = claim_completion(&mut flight, tag, tag);
    assert(duplicate.is_none() && flight.is_none());
    let done = transition(phase, Action::Finish);
    assert(done == Some(3u8));
    result
}
}

macro_rules! checked_recovery {
    (fn consumed_prefix($n:ident: usize, $p:ident: usize) -> usize $cut:block
     fn withdraw<T>($s:ident: &mut Option<T>, $i:ident: usize, $k:ident: usize) -> Option<T> $take:block) => {
        verus! {
            fn consumed_prefix($n:usize, $p:usize) -> (out:usize)
                ensures out <= $n,
                    $p <= $n ==> out + $p == $n,
                    $p > $n ==> out == $n,
            $cut
            pub(crate) fn withdraw<T>($s:&mut Option<T>, $i:usize, $k:usize) -> (out:Option<T>)
                ensures
                    $i >= $k ==> out == *old($s) && final($s).is_none(),
                    $i < $k ==> out.is_none() && *final($s) == *old($s),
            $take
        }
    }
}
recovery_steps!(checked_recovery);
verus! {
// One arbitrary slot at a frozen SQ head. A cancellation or a lost
// receiver cannot make a consumed slot part of the unsubmitted suffix.
fn recover_once<T>(v:T, n:usize, pending:usize, i:usize, token:u64, lose:bool) -> (out:T)
    requires i < n,
    ensures out == v,
{
    let k = consumed_prefix(n,pending);
    let mut slot = Some(v);
    let started = transition(0,Action::Start).unwrap();
    let refused = transition(started,Action::Cancel);
    assert(refused.is_none());
    let early = withdraw(&mut slot,i,k);
    if i >= k {
        assert(pending <= n && i + pending >= n);
        assert(slot.is_none());
        early.unwrap()
    } else {
        assert(early.is_none());
        if lose {
            let lost = transition(started,Action::Lose).unwrap();
            assert(lost == 4);
        }
        let value = claim_completion(&mut slot,token,token).unwrap();
        let repeat = claim_completion(&mut slot,token,token);
        assert(repeat.is_none());
        value
    }
}
}

macro_rules! checked_fence {
    (fn can_fence($n:ident: usize, $k:ident: usize, $p:ident: usize) -> bool $arm:block
     fn witnessed($a:ident: bool, $t:ident: u64, $r:ident: i32) -> bool $ack:block
     fn after_drain<T>($s:ident: &mut Option<T>, $c:ident: bool) -> Option<T> $take:block) => {
        verus! {
            fn can_fence($n:usize, $k:usize, $p:usize) -> (ok:bool)
                ensures ok <==> $k == $n && $p == 0,
            $arm
            pub(crate) fn witnessed($a:bool, $t:u64, $r:i32) -> (ok:bool)
                ensures ok <==> $a && $t == u64::MAX && $r == 0,
            $ack
            pub(crate) fn after_drain<T>($s:&mut Option<T>, $c:bool) -> (out:Option<T>)
                ensures
                    $c ==> out == *old($s) && final($s).is_none(),
                    !$c ==> out.is_none() && *final($s) == *old($s),
            $take
        }
    }
}
fence_steps!(checked_fence);
verus! {
// Arbitrary history of normal CQEs, wrong tokens and failed markers.
// Kernel assumption: an acknowledged IO_DRAIN orders the consumed prefix.
spec fn matches_data_or_drain(e:(u64,i32), id:u64,pending:usize,submitted:bool)->bool {
    e.0 == id || (pending == 0 && submitted && e == (u64::MAX,0i32))
}
spec fn terminal(events:Seq<(u64,i32)>, id:u64,pending:usize,submitted:bool)->bool {
    exists|j:int| 0<=j<events.len() && matches_data_or_drain(#[trigger] events[j],id,pending,submitted)
}
// Err retains ownership with the reaper. Only Ok may be reclaimed.
fn drain_history<T>(v:T, n:usize, pending:usize, id:u64, submitted:bool,
                    events:Vec<(u64,i32)>) -> (out:Result<T,T>)
    requires id < u64::MAX, id % 256 < n <= 256,
    ensures
        out == Ok::<T,T>(v) || out == Err::<T,T>(v),
        out.is_ok() <==> terminal(events@,id,pending,submitted),
{
    let k = consumed_prefix(n,pending);
    let armed = can_fence(n,k,pending) && submitted;
    let mut slot = Some(v);
    let mut i = 0usize;
    while i < events.len()
        invariant
            slot == Some(v), i <= events@.len(), id < u64::MAX, id % 256 < n <= 256,
            armed == (pending == 0 && submitted),
            forall|j:int| 0 <= j < i ==> !matches_data_or_drain(#[trigger] events@[j],id,pending,submitted),
        decreases events.len() - i,
    {
        let (token,rc) = events[i];
        let ack = witnessed(armed,token,rc);
        let value = if ack {
            after_drain(&mut slot,ack)
        } else {
            claim_completion(&mut slot,id,token)
        };
        if value.is_some() {
            assert(events@[i as int].0 == id || events@[i as int] == (u64::MAX,0i32));
            assert(slot.is_none());
            let duplicate = after_drain(&mut slot,true);
            assert(duplicate.is_none());
            assert(terminal(events@,id,pending,submitted));
            return Ok(value.unwrap());
        }
        assert(!matches_data_or_drain(events@[i as int],id,pending,submitted));
        i += 1;
    }
    Err(slot.unwrap())
}
}

macro_rules! generation {
    (fn data_tag($e:ident:u64,$i:ident:usize)->Option<u64> $tag:block
     fn data_index($t:ident:u64)->usize $index:block) => {
        verus! {
            fn data_tag($e:u64,$i:usize)->(out:Option<u64>)
                ensures out.is_some() <==> $e < u64::MAX / 256 && $i < 256,
                    out.is_some() ==> out.unwrap() == $e * 256 + $i && out.unwrap() < u64::MAX,
            $tag
            fn data_index($t:u64)->(out:usize)
                ensures out == $t % 256, out<256,
            $index
        }
    }
}
generation_steps!(generation);

verus! {
fn stale_completion<T>(owner:T,earlier:u64,current:u64,i:usize,j:usize)
    ->(out:Option<T>)
    requires earlier < current, current < u64::MAX / 256, i<256, j<256,
    ensures out == Some(owner),
{
    let stale=data_tag(earlier,i).unwrap();
    let live=data_tag(current,j).unwrap();
    assert(stale < live);
    assert(live % 256 == j) by(nonlinear_arith)
        requires live == current * 256 + j, j < 256;
    let slot=data_index(live);
    assert(slot==j);
    let mut data=Some(owner);
    let old=claim_completion(&mut data,live,stale);
    assert(old.is_none());
    let marker=claim_completion(&mut data,live,u64::MAX);
    assert(marker.is_none());
    claim_completion(&mut data,live,live)
}
}

// Model a nonempty initialized allocation independently of the observer.
// None is a write. Some is the environment's possible read image, even
// for a lost CQE. Only the kernel step can replace submitted bytes.
use vstd::atomic::PAtomicU8;
use vstd::raw_ptr::{allocate, deallocate, ptr_mut_write, ptr_mut_read, PointsTo, Dealloc};
use vstd::layout::{layout_for_type_is_valid, size_of, align_of};
verus! {
struct FlightRight<T> {
    data: *mut T,
    bytes: Tracked<PointsTo<T>>,
    free: Tracked<Dealloc>,
}

spec fn holds<T>(r:FlightRight<T>, v:T)->bool {
    &&& r.bytes@.ptr() == r.data
    &&& r.bytes@.is_init()
    &&& r.bytes@.value() == v
    &&& r.free@.addr() == r.data.addr()
    &&& r.free@.provenance() == r.data@.provenance
    &&& r.free@.size() == size_of::<T>()
    &&& r.free@.align() == align_of::<T>()
}

// A release consumes exactly the rights returned by the completion cut.
// The caller must first own a terminal completion or an unentered tail.
fn release_payload<T>(r:FlightRight<T>,Ghost(v):Ghost<T>)->(out:T)
    requires holds(r,v), size_of::<T>()>0,
    ensures out==v,
{
    let FlightRight{data,bytes:Tracked(mut payload),free:Tracked(free)}=r;
    let value=ptr_mut_read(data,Tracked(&mut payload));
    let tracked raw=payload.into_raw();
    deallocate(data as *mut u8,core::mem::size_of::<T>(),core::mem::align_of::<T>(),Tracked(raw),Tracked(free));
    value
}

fn frozen_io<T:Copy>(v:T,image:Option<T>,epoch:u64,n:usize,index:usize,pending:usize,armed:bool,
                    events:Vec<(u64,i32)>)->(out:Result<T,FlightRight<T>>)
    requires size_of::<T>()>0, epoch<u64::MAX/256, index<n<=256,
    ensures
        out.is_ok() <==> (index>=consumed_prefix_spec(n,pending)
            || terminal(events@,(epoch*256+index) as u64,pending,armed)),
        match out {
            Ok(value)=>value==post_image(v,image,n,index,pending),
            Err(right)=>holds(right,post_image(v,image,n,index,pending))
        },
{
    layout_for_type_is_valid::<T>();
    let (raw,Tracked(region),Tracked(free))=allocate(core::mem::size_of::<T>(),core::mem::align_of::<T>());
    let tracked mut mem=region.into_typed::<T>(raw.addr());
    let data=raw as *mut T;
    ptr_mut_write(data,Tracked(&mut mem),v);
    let right=FlightRight{data,bytes:Tracked(mem),free:Tracked(free)};
    assert(holds(right,v));
    let (gate,Tracked(mut state))=PAtomicU8::new(0);
    let start=transition(0,Action::Start).unwrap();
    let began=gate.compare_exchange(Tracked(&mut state),0,start);
    assert(began.is_ok());
    // A stale cancelling observer cannot take back the started write.
    let cancel=transition(0,Action::Cancel).unwrap();
    let attempted=gate.compare_exchange(Tracked(&mut state),0,cancel);
    assert(attempted == Err::<u8,u8>(start));
    let retry=transition(attempted.unwrap_err(),Action::Cancel);
    assert(retry.is_none());
    let consumed=consumed_prefix(n,pending);
    let mut slot=Some(right);
    if let Some(tail)=withdraw(&mut slot,index,consumed) {
        let done=transition(start,Action::Finish).unwrap();
        let won=gate.compare_exchange(Tracked(&mut state),start,done);
        assert(won.is_ok());
        return Ok(release_payload(tail,Ghost(v)));
    }
    let lost=transition(start,Action::Lose).unwrap();
    let won=gate.compare_exchange(Tracked(&mut state),start,lost);
    assert(won.is_ok());
    let tag=data_tag(epoch,index).unwrap();
    assert(tag % 256 == index) by(nonlinear_arith)
        requires tag == epoch*256+index,index<256;
    let mut live=slot.unwrap();
    // Model an arbitrary completed kernel prefix write. No assumption
    // about the receipt state authorizes a read of the new bytes.
    if let Some(replacement)=image {
        ptr_mut_write(live.data,Tracked(live.bytes.borrow_mut()),replacement);
    }
    let ghost after=post_image(v,image,n,index,pending);
    assert(holds(live,after));
    match drain_history(live,n,pending,tag,armed,events) {
        Ok(final_right)=>Ok(release_payload(final_right,Ghost(after))),
        Err(retained)=>Err(retained),
    }
}
spec fn post_image<T>(v:T,image:Option<T>,n:usize,index:usize,pending:usize)->T {
    if index>=consumed_prefix_spec(n,pending) {v}
    else {match image {None=>v,Some(bytes)=>bytes}}
}

fn frozen_read<const N:usize>(v:[u8;N],image:[u8;N],changed:usize,
    epoch:u64,n:usize,index:usize,pending:usize,armed:bool,events:Vec<(u64,i32)>)
    -> (out:Result<[u8;N],FlightRight<[u8;N]>>)
    requires N>0, size_of::<[u8;N]>()>0, changed<=N,
             epoch<u64::MAX/256,index<n<=256,
             forall|j:int| changed<=j<N ==> #[trigger] image[j]==v[j],
    ensures
        out.is_ok() <==> (index>=consumed_prefix_spec(n,pending)
            || terminal(events@,(epoch*256+index) as u64,pending,armed)),
        match out { Ok(bytes)=>forall|j:int| changed<=j<N ==> #[trigger] bytes[j]==v[j], Err(r)=>holds(r,image) },
        index>=consumed_prefix_spec(n,pending) ==> out==Ok::<[u8;N],FlightRight<[u8;N]>>(v),
{
    frozen_io(v,Some(image),epoch,n,index,pending,armed,events)
}

spec fn consumed_prefix_spec(n:usize,pending:usize)->int {
    if pending>n {n as int} else {n-pending}
}
}

macro_rules! checked_retry {
    (fn retry_phase($p:ident:&mut u8,$r:ident:Result<u8,u8>)->bool $body:block) => {
        verus! {
            fn retry_phase($p:&mut u8,$r:Result<u8,u8>)->(ok:bool)
                ensures ok==$r.is_ok(), *final($p)==match $r {Ok(_)=>*old($p),Err(actual)=>actual},
            $body
        }
    };
}
gate_retry!(checked_retry);

verus! {
// The first CAS can lose to start or cancel. The second can lose
// only to a terminal transition. A no-op rejection needs no CAS.
fn two_losses(ours:Action,first:Action,second:Action)
    requires decide(0,ours).is_some(), decide(0,first).is_some(),
        decide(decide(0,first).unwrap(),second).is_some(),
{
    let (gate,Tracked(mut right))=PAtomicU8::new(0);
    let mut phase=gate.load(Tracked(&right));
    let candidate=transition(phase,ours).unwrap();
    let other=transition(0,first).unwrap();
    let first_win=gate.compare_exchange(Tracked(&mut right),0,other);
    assert(first_win.is_ok());
    let missed=gate.compare_exchange(Tracked(&mut right),phase,candidate);
    let won=retry_phase(&mut phase,missed);
    assert(!won && phase==other);
    if let Some(next)=transition(phase,ours) {
        let terminal=transition(other,second).unwrap();
        let second_win=gate.compare_exchange(Tracked(&mut right),other,terminal);
        assert(second_win.is_ok());
        let failed=gate.compare_exchange(Tracked(&mut right),phase,next);
        let finished=retry_phase(&mut phase,failed);
        assert(!finished && phase==terminal);
        let no_retry=transition(phase,ours);
        assert(no_retry.is_none());
    }
}
}

macro_rules! checked_marker {
    ($enum:item
     fn replacement_due($a:ident:bool,$c:ident:&mut u8)->bool $due:block
     fn marker_state($m:ident:Marker,$n:ident:usize)->Marker $body:block) => {
        verus! {
            $enum
            fn replacement_due($a:bool,$c:&mut u8)->(out:bool)
                ensures out==($a && *old($c)==1),
                    *final($c)==if $a && *old($c)>0 {*old($c)-1} else {*old($c) as int},
                    out ==> *final($c)==0,
            $due
            fn marker_state($m:Marker,$n:usize)->(out:Marker)
                ensures (out==Marker::Armed) == ($m==Marker::Armed || ($m==Marker::Queued && $n==0)),
                    (out==Marker::Queued) == ($m==Marker::Queued && $n==1),
                    $m==Marker::Absent ==> out==Marker::Absent,
            $body
        }
    }
}
marker_steps!(checked_marker);

verus! {
// Enter retries refer to the same queued marker. A malformed SQ depth
// or unsubmitted data suffix can never become authority for a drain.
fn interrupted_marker<T>(total:usize,consumed:usize,pending:usize,observations:Vec<usize>,
    rc:i32,owner:&mut Option<T>)->(out:Option<T>)
    ensures out.is_some() ==> total==consumed && pending==0 && rc==0 &&
        (exists|j:int|0<=j<observations.len() && #[trigger] observations@[j]==0),
        out.is_some() ==> out==*old(owner) && final(owner).is_none(),
        out.is_none() ==> *old(owner)==*final(owner),
{
    let mut m=if can_fence(total,consumed,pending){Marker::Queued}else{Marker::Absent};
    let mut i=0usize;
    while i<observations.len()
        invariant i<=observations.len(),
            m!=Marker::Absent ==> total==consumed && pending==0,
            m==Marker::Armed ==> exists|j:int|0<=j<i && #[trigger] observations@[j]==0,
        decreases observations.len()-i,
    {
        let n=observations[i];
        m=marker_state(m,n);
        if n==0 {assert(observations@[i as int]==0);}
        i+=1;
    }
    let confirmation=witnessed(matches!(m,Marker::Armed),u64::MAX,rc);
    if confirmation { proof {
        assert(m==Marker::Armed);
        assert(m!=Marker::Absent);
        assert(rc==0);
        assert(total==consumed && pending==0 && rc==0);
        let j=choose|j:int|0<=j<i && #[trigger] observations@[j]==0;
        assert(0<=j<observations.len() && observations@[j]==0);
    }}
    after_drain(owner,confirmation)
}
}

verus! {
// Both successful markers cover the same frozen prefix.
fn redundant_drain<T>(total:usize,consumed:usize,pending:usize,first_depth:usize,
    next_depth:usize,rc:i32,late:i32,owner:&mut Option<T>)->(out:(Option<T>,Option<T>))
    ensures out.0.is_some() || out.1.is_some() ==> total==consumed && pending==0 &&
        first_depth==0 && (rc==0 || late==0),
        out.0.is_some() ==> out.1.is_none() && out.0==*old(owner),
        out.1.is_some() ==> out.1==*old(owner),
        out.0.is_none() && out.1.is_none() ==> *final(owner)==*old(owner),
{
    let first=if can_fence(total,consumed,pending) {Marker::Queued} else {Marker::Absent};
    let armed=matches!(marker_state(first,first_depth),Marker::Armed);
    let mut scans=1u8;
    let due=replacement_due(armed,&mut scans);
    let replacement=if due && can_fence(total,consumed,next_depth) {Marker::Queued} else {Marker::Absent};
    let again=replacement_due(armed,&mut scans); assert(!again);
    assert(replacement==Marker::Queued ==> armed && next_depth==0);
    let a=after_drain(owner,witnessed(armed,u64::MAX,rc));
    let b=after_drain(owner,witnessed(armed,u64::MAX,late));
    (a,b)
}
}
