// A normal CQ window stops at the first invalid receipt. The reaper
// may consume later entries only through its separate frozen-batch path.
// Loop invariants in src/ are attributes on statements, which need this feature.
// It must stand at the start of the root, so clients include the support file.
#![feature(proc_macro_hygiene)]
include!("support/drain_batch.rs");

verus! {
spec fn live_tag<T>(v: Seq<Option<Entry<T>>>, t:u64)->bool {
    let i=t as int%256;
    i<v.len() && v[i].is_some() && v[i].unwrap().token==t
}

spec fn keeps_rights<T>(v:Seq<Option<Entry<FlightRight<T>>>>, image:Seq<T>)->bool {
    &&& v.len()==image.len()
    &&& forall|j:int|0<=j<v.len() && (#[trigger] v[j]).is_some()
        ==> holds(v[j].unwrap().payload,image[j])
}

spec fn receipt<T>(initial:Seq<Option<Entry<FlightRight<T>>>>,image:Seq<T>,
        tags:Seq<u64>,k:int,value:T)->bool {
    let i=tags[k] as int%256;
    &&& live_tag(initial,tags[k])
    &&& value==image[i]
    &&& !received(initial[i],i,tags,k)
}

spec fn delivered<T>(initial:Seq<Option<Entry<FlightRight<T>>>>,image:Seq<T>,
        tags:Seq<u64>,values:Seq<T>)->bool {
    forall|k:int|0<=k<values.len() ==> receipt(initial,image,tags,k,#[trigger] values[k])
}

// The prefix length is the number of delivered values. A full window
// may be empty (e.g. an interrupted enter). A short prefix is fatal.
// The kernel must already have finished each matching operation.
// Induction step between two CQ windows. A new generation may change
// exactly one empty position and its image. Earlier receipts cannot take it.
fn refill_generation<T>(slots:&mut [Option<Entry<FlightRight<T>>>],left:&mut usize,
    i:usize, epoch:u64, previous:u64, job:FlightRight<T>, journal:&mut Vec<u8>, Ghost(value):Ghost<T>,
    Ghost(image):Ghost<Seq<T>>)
    requires keeps_rights(old(slots)@,image), holds(job,value),
        i<old(slots).len()<=256, old(slots)@[i as int].is_none(),
        *old(left)==remaining(old(slots)@,old(slots)@.len()), *old(left)<256,
        previous<epoch<u64::MAX/256,
    ensures keeps_rights(final(slots)@,image.update(i as int,value)),
        *final(left)==remaining(final(slots)@,final(slots)@.len()),
        *final(left)==*old(left)+1, final(journal)@ == old(journal)@.push(i as u8),
        final(slots)@ == old(slots)@.update(i as int,Some(Entry {
            token:(epoch*256+i) as u64, payload:job })),
{
    let token=data_tag(epoch,i).unwrap();
    let stale=data_tag(previous,i).unwrap();
    active_count::install(slots,i,Entry{token,payload:job},left,journal);
    proof {
        assert(slots@.update(i as int,None) =~= old(slots)@);
        subtract_claim(slots@,i as int,slots@.len());
        assert(keeps_rights(slots@,image.update(i as int,value)));
    }
    let hit=active_cqe(slots,stale,left);
    assert(hit.is_none());
}

fn active_prefix<T>(slots:&mut [Option<Entry<FlightRight<T>>>],left:&mut usize,
    tags:&[u64],Ghost(image):Ghost<Seq<T>>)->(values:Vec<T>)
    requires size_of::<T>()>0,keeps_rights(old(slots)@,image),
        *old(left)==remaining(old(slots)@,old(slots)@.len()),
    ensures keeps_rights(final(slots)@,image),
        *final(left)==remaining(final(slots)@,final(slots)@.len()),
        *final(left)+values.len()==*old(left),
        values.len()<=tags.len(),
        values.len()<tags.len() ==> !live_tag(final(slots)@,tags@[values.len() as int]),
        delivered(old(slots)@,image,tags@,values@),
        forall|j:int|0<=j<old(slots).len() ==> #[trigger] final(slots)@[j]==
            if received(old(slots)@[j],j,tags@,values.len() as int) {None} else {old(slots)@[j]},
{
    let mut out=Vec::new();
    let mut k=0usize;
    while k<tags.len()
        invariant size_of::<T>()>0, old(slots).len()==image.len(), k==out.len(), k<=tags.len(),keeps_rights(slots@,image),
            *left==remaining(slots@,slots@.len()), *left+k==*old(left),
            forall|h:int|0<=h<out@.len() ==> receipt(old(slots)@,image,tags@,h,#[trigger] out@[h]),
            forall|j:int|0<=j<old(slots).len() ==> #[trigger] slots@[j]==
                if received(old(slots)@[j],j,tags@,k as int) {None} else {old(slots)@[j]},
        decreases tags.len()-k,
    {
        let t=tags[k];
        let ghost i=t as int%256;
        let ghost prior=slots@;
        let fetched=active_cqe(slots,t,left);
        if fetched.is_none() {
            assert(slots@==prior);
            if cfg!(lost_active_prefix_control) && out.len()>0 {let _=out.pop();}
            return out;
        }
        assert(i<prior.len());
        assert(prior[i].is_some());
        assert(i<old(slots).len());
        assert(prior[i]==old(slots)@[i]);
        let entry=fetched.unwrap();
        let value=release_payload(entry.payload,Ghost(image[i]));
        let ghost previous=out@;
        assert(live_tag(old(slots)@,t));
        assert(!received(old(slots)@[i],i,tags@,k as int));
        assert(value==image[i]);
        out.push(value);
        proof {
            assert forall|h:int|0<=h<out@.len() implies receipt(old(slots)@,image,tags@,h,#[trigger] out@[h]) by {
                if h<k {
                    assert(out@[h]==previous[h]);
                    assert(receipt(old(slots)@,image,tags@,h,previous[h]));
                } else {
                    assert(h==k && tags@[h]==t && out@[h]==value);
                }
            }
        }
        proof {
            assert forall|j:int|0<=j<old(slots).len() implies #[trigger] slots@[j]==
                if received(old(slots)@[j],j,tags@,k+1) {None} else {old(slots)@[j]} by {
                let v=old(slots)@[j];
                if j==i {
                    assert(tags@[k as int]==v.unwrap().token);
                    assert(received(v,j,tags@,k+1));
                } else if received(v,j,tags@,k+1) {
                    let h=choose|h:int|0<=h<k+1 && #[trigger] tags@[h]==v.unwrap().token;
                    assert(h<k);
                    assert(received(v,j,tags@,k as int));
                }
            }
        }
        k+=1;
    }
    out
}
}

verus! {
// The owner can also disconnect after a valid window. No reinitialization
// of the slot image or recovery rights is allowed at that boundary.
fn active_then_disconnected<T>(slots:&mut [Option<Entry<FlightRight<T>>>],
    mut left:usize,tags:&[u64],total:usize,pending:usize,pushed:bool,
    passes:&Vec<PhysicalScan>,capacity:usize,depth:usize,exited:bool,
    Ghost(image):Ghost<Seq<T>>)->(out:(Vec<T>,usize,Option<usize>))
    requires size_of::<T>()>0,keeps_rights(old(slots)@,image),
        left==remaining(old(slots)@,old(slots)@.len()),
        old(slots).len()<=total<=depth,0<depth<=capacity,
        forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j].unwrap().token<u64::MAX,
    ensures keeps_rights(final(slots)@,image),
        delivered(old(slots)@,image,tags@,out.0@),out.0.len()<=tags.len(),
        forall|j:int|0<=j<final(slots).len() && (#[trigger] final(slots)@[j]).is_some()
            ==> final(slots)@[j]==old(slots)@[j]
                && !received(old(slots)@[j],j,tags@,out.0.len() as int),
        out.1+(if out.2.is_some() {out.2.unwrap() as int} else {0int})==capacity,
        out.2.is_some() ==> out.2==Some(depth) && out.1==capacity-depth,
        out.1==capacity <==> out.2.is_none(),
        out.2.is_none() <==> exited &&
            (forall|j:int|0<=j<final(slots).len() ==> (#[trigger] final(slots)@[j]).is_none()),
{
    let values=active_prefix(slots,&mut left,tags,Ghost(image));
    let ghost cut=slots@;
    assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
        implies slots@[j].unwrap().token<u64::MAX
            && holds(slots@[j].unwrap().payload,image[j]) by {
        assert(slots@[j]==old(slots)@[j]);
    }
    let dispose=|x:Entry<FlightRight<T>>| requires releasable(x), {reclaim_terminal(x)};
    assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
        implies dispose.requires((slots@[j].unwrap(),)) by {
        assert(releasable(slots@[j].unwrap()));
    }
    let (free,retained)=disconnected_history(slots,total,pending,pushed,passes,
        capacity,depth,exited,dispose,Ghost(image));
    assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
        implies slots@[j]==old(slots)@[j]
            && !received(old(slots)@[j],j,tags@,values.len() as int) by {
        assert(slots@[j]==cut[j]);
    }
    (values,free,retained)
}
}
