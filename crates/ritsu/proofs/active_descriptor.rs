// Compose the exact production claim, status routing and thaw with
// typed raw payload rights and a separate permission per descriptor.
#![feature(proc_macro_hygiene)]
include!("support/drain_batch.rs");
include!("support/descriptor_release.rs");
include!("support/freeze_payload.rs");
#[path = "../src/flight_pair.rs"]
mod flight_pair;
use std::mem::ManuallyDrop;

verus! {
struct Frozen<F,B> {
    pair:ManuallyDrop<(PPtr<F>,B)>,
    permission:Tracked<DescriptorRight<F>>,
}

spec fn owns_descriptor<F,B>(v:Frozen<F,B>)->bool {
    &&& v.permission@.pptr()==v.pair@.0
    &&& v.permission@.is_init()
}

fn active_descriptor<F,B>(slots:&mut [Option<Entry<FlightRight<Frozen<F,B>>>>],
    left:&mut usize,tag:u64,rc:i32,Ghost(image):Ghost<Seq<Frozen<F,B>>>)
    ->(out:Option<(F,B,Result<usize,i32>)>)
    requires size_of::<Frozen<F,B>>()>0,image.len()==old(slots).len(),
        *old(left)==remaining(old(slots)@,old(slots)@.len()),
        forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> holds(old(slots)@[j].unwrap().payload,image[j]) && owns_descriptor(image[j]),
    ensures *final(left)==remaining(final(slots)@,final(slots)@.len()),
        *final(left) as int+(if out.is_some(){1int}else{0int})==*old(left),
        forall|j:int|0<=j<final(slots).len() && (#[trigger] final(slots)@[j]).is_some()
            ==> holds(final(slots)@[j].unwrap().payload,image[j]) && owns_descriptor(image[j]),
        {
            let i=tag as int%256;
            let hit=i<old(slots).len() && old(slots)@[i].is_some()
                && old(slots)@[i].unwrap().token==tag;
            &&& out.is_some()==hit
            &&& final(slots)@==if hit {old(slots)@.update(i,None)} else {old(slots)@}
            &&& hit ==> out.unwrap().0==image[i].permission@.value()
                && out.unwrap().1==image[i].pair@.1
        },
        out.is_some() && rc>=0 ==> out.unwrap().2.is_ok() && out.unwrap().2.unwrap()==rc,
        out.is_some() && rc<0 ==> out.unwrap().2.is_err() && out.unwrap().2.unwrap_err()==
            (if rc==i32::MIN {i32::MAX as int} else {-(rc as int)}),
{
    let ghost i=tag as int%256;
    let claimed=active_cqe(slots,tag,left);
    let status=if cfg!(false_success_control) {0i32} else {rc};
    let resolved=flight_pair::resolve_slot(claimed,status);
    let (entry,result)=match resolved {Some(pair)=>pair,None=>return None};
    let payload=release_payload(entry.payload,Ghost(image[i]));
    let (descriptor,buffer)=flight_pair::thaw_pair(payload.pair);
    let (closed,loan)=release_descriptor(descriptor,buffer,payload.permission);
    let ghost after=slots@;
    let replay=active_cqe(slots,tag,left);
    assert(replay.is_none());
    assert(slots@==after);
    Some((closed,loan,result))
}
}

verus! {
// Two independent typed descriptors can carry equal values. The stale
// generation and the duplicate must neither spend credit nor thaw a peer.
fn paired_receipts<F,B>(first:F,second:F,a:B,b:B,err:i32,n:i32)
    ->(out:((F,B,Result<usize,i32>),(F,B,Result<usize,i32>)))
    requires size_of::<Frozen<F,B>>()>0,err<0,n>=0,
    ensures out.0.0==second,out.0.1==b,out.0.2.is_err(),
        out.0.2.unwrap_err()==(if err==i32::MIN {i32::MAX as int} else {-(err as int)}),
        out.1.0==first,out.1.1==a,out.1.2.is_ok(),out.1.2.unwrap()==n,
{
    let (x,xp)=PPtr::new(first);
    let (y,yp)=PPtr::new(second);
    let left_pair=Frozen{pair:flight_pair::hold_pair(x,a),permission:xp};
    let right_pair=Frozen{pair:flight_pair::hold_pair(y,b),permission:yp};
    let ghost image=seq![left_pair,right_pair];
    let mut slots=Vec::new();
    slots.push(Some(Entry{token:256,payload:freeze(left_pair)}));
    slots.push(Some(Entry{token:257,payload:freeze(right_pair)}));
    let mut left=2usize;
    proof {
        reveal_with_fuel(remaining,3);
        assert(remaining(slots@,slots@.len())==2);
        assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
            implies holds(slots@[j].unwrap().payload,image[j]) && owns_descriptor(image[j]) by {
            assert(j==0 || j==1);
        }
    }
    let stale=active_descriptor(slots.as_mut_slice(),&mut left,1,n,Ghost(image));
    assert(stale.is_none() && left==2);
    let failed=active_descriptor(slots.as_mut_slice(),&mut left,257,err,Ghost(image)).unwrap();
    let duplicate=active_descriptor(slots.as_mut_slice(),&mut left,257,n,Ghost(image));
    assert(duplicate.is_none() && left==1);
    let success=active_descriptor(slots.as_mut_slice(),&mut left,256,n,Ghost(image)).unwrap();
    assert(left==0);
    (failed,success)
}
}

verus! {
// A late CQE or confirmed fence consumes both the raw header and the
// descriptor permission. No ordinary Drop on Frozen can substitute for this.
fn close_late<F,B>(x:Entry<FlightRight<Frozen<F,B>>>)
    requires releasable(x),owns_descriptor(x.payload.bytes@.value()),
{
    let ghost original=x.payload.bytes@.value();
    let header=release_payload(x.payload,Ghost(original));
    let (fd,buf)=flight_pair::thaw_pair(header.pair);
    let (closed,returned)=release_descriptor(fd,buf,header.permission);
    assert(closed==original.permission@.value() && returned==original.pair@.1);
}

fn disconnect_after_claim<F,B>(slots:&mut [Option<Entry<FlightRight<Frozen<F,B>>>>],
    mut left:usize,tag:u64,rc:i32,total:usize,pending:usize,pushed:bool,
    scans:&Vec<PhysicalScan>,capacity:usize,depth:usize,exited:bool,
    Ghost(image):Ghost<Seq<Frozen<F,B>>>)
    ->(out:(Option<(F,B,Result<usize,i32>)>,usize,Option<usize>))
    requires size_of::<Frozen<F,B>>()>0,image.len()==old(slots).len(),
        left==remaining(old(slots)@,old(slots)@.len()),
        old(slots).len()<=total<=depth,0<depth<=capacity,
        forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j].unwrap().token<u64::MAX
                && holds(old(slots)@[j].unwrap().payload,image[j]) && owns_descriptor(image[j]),
    ensures {
        let i=tag as int%256;
        let hit=i<old(slots).len() && old(slots)@[i].is_some()
            && old(slots)@[i].unwrap().token==tag;
        &&& out.0.is_some()==hit
        &&& hit ==> final(slots)@[i].is_none()
            && out.0.unwrap().0==image[i].permission@.value()
            && out.0.unwrap().1==image[i].pair@.1
            && out.0.unwrap().2.is_ok()==(rc>=0)
    },
    forall|j:int|0<=j<final(slots).len() && (#[trigger] final(slots)@[j]).is_some()
        ==> final(slots)@[j]==old(slots)@[j]
            && holds(final(slots)@[j].unwrap().payload,image[j]) && owns_descriptor(image[j]),
    out.1+(if out.2.is_some(){out.2.unwrap() as int}else{0int})==capacity,
    out.2.is_some() ==> out.2==Some(depth) && out.1==capacity-depth,
    out.2.is_none() <==> exited &&
        (forall|j:int|0<=j<final(slots).len() ==> (#[trigger] final(slots)@[j]).is_none()),
{
    let receipt=active_descriptor(slots,&mut left,tag,rc,Ghost(image));
    let ghost cut=slots@;
    let dispose=|x:Entry<FlightRight<Frozen<F,B>>>|
        requires releasable(x),owns_descriptor(x.payload.bytes@.value()),
        {close_late(x)};
    assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
        implies dispose.requires((slots@[j].unwrap(),)) && slots@[j].unwrap().token<u64::MAX by {
        assert(slots@[j]==old(slots)@[j]);
        assert(releasable(slots@[j].unwrap()));
    }
    let (free,charge)=disconnected_history(slots,total,pending,pushed,scans,
        capacity,depth,exited,dispose,Ghost(image));
    assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
        implies slots@[j]==old(slots)@[j] && owns_descriptor(image[j]) by {
        assert(slots@[j]==cut[j]);
    }
    let refund=if cfg!(early_typed_refund_control) {None} else {charge};
    assert(refund.is_some() || exited);
    (receipt,free,refund)
}
}
