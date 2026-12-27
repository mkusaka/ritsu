// Compose the exact production claim, status routing and thaw with
// typed raw payload rights and a separate permission per descriptor.
#![feature(proc_macro_hygiene)]
include!("support/drain_batch.rs");
include!("support/descriptor_release.rs");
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
