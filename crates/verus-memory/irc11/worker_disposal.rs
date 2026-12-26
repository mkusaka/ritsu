// Start with an ordinary value and an empty staging cell. Consume the
// same initialized permission after the stolen terminal round and both
// final counter releases. The output contains only proof history, the
// observer disposition, and the two actual lease return bits.
// A captured worker wake is handled separately in worker_replacement.
include!("worker_stop.rs");

verus! {
fn stolen_disposal<F,H,T>(future:F,src:&LaneReceipt,dst:&LaneReceipt,handle:H,value:Option<T>,
        parent:Option<usize>,early:bool,abandoned:bool,before:bool,clean:bool,
        free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,
        embedded:bool,upgrade:bool,worker_first:bool,copies:usize,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>,Ghost(a):Ghost<Admission>,
        Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>)
        ->(out:(Ghost<counter::Disposal<F>>,H,bool,Option<T>,Option<T>,Option<usize>,Option<usize>,u8,u8,bool))
    requires copies<usize::MAX,crossing(x,a,r),staged(stage,x),src.worker!=dst.worker,
        matches_lane(*src,x.origin),matches_lane(*dst,a.trace),
        admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
        early ==> value.is_none(),abandoned && before ==> early,
    ensures out.0@.closed(),out.9 ==> upgrade,
        final(free)@==old(free)@,*final(live)==*old(live),*final(count)==*old(count),
        out.1==handle,out.2==!early,
        out.3==if abandoned || !clean {None} else {value},
        out.4==if abandoned || !clean {value} else {None},
        out.5==if abandoned && before {None} else {parent},
        out.6==if abandoned && before {parent} else {None},
        src.previous|out.7==x.origin.mask[x.origin.release].next,
        dst.previous|out.8==a.trace.mask[a.trace.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        r.initial.gate.start.contains(x.initialized),a.trace.mask[a.next].end.contains(a.cleaned),
{
    let (cell,Tracked(mut token))=PCell::new(None::<Cargo<Payload<F>>>);
    let lease=Payload::new(future);
    let ghost initial=lease;
    let registry=counter::bind(&lease,embedded);
    let (empty,owner,run,seen,rejected,wake,removed,due,returned,bit)=payload_round(
        &cell,Tracked(&mut token),src,dst,lease,handle,value,parent,early,abandoned,before,clean,
        free,live,count,capacity,current,put,head,take,previous,Ghost(set),Ghost(r),Ghost(a),
        Ghost(stage),Ghost(x));
    let slot=cell.into_inner(Tracked(token));
    assert(slot.is_none() && due.is_none());
    proof {counter::same_storage(registry,initial,empty);}
    let (won,disposed)=counter::observer_lifetime(registry,empty,upgrade,worker_first,copies);
    assert(disposed@.address==initial.body);
    (disposed,owner,run,seen,rejected,wake,removed,returned,bit,won)
}
}
