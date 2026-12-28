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

spec fn live_tag<T>(v: Seq<Option<Entry<T>>>, t:u64)->bool {
    let i=t as int%256;
    i<v.len() && v[i].is_some() && v[i].unwrap().token==t
}

spec fn keeps_rights<F,B>(v:Seq<Option<Entry<FlightRight<Frozen<F,B>>>>>, image:Seq<Frozen<F,B>>)->bool {
    &&& v.len()==image.len()
    &&& forall|j:int|0<=j<v.len() && (#[trigger] v[j]).is_some()
        ==> holds(v[j].unwrap().payload,image[j]) && owns_descriptor(image[j])
}

spec fn receipt<F,B>(initial:Seq<Option<Entry<FlightRight<Frozen<F,B>>>>>,
    image:Seq<Frozen<F,B>>,tags:Seq<u64>,codes:Seq<i32>,k:int,value:(F,B,Result<usize,i32>))->bool {
    let i=tags[k] as int%256;
    let rc=codes[k];
    &&& live_tag(initial,tags[k])
    &&& value.0==image[i].permission@.value()
    &&& value.1==image[i].pair@.1
    &&& !received(initial[i],i,tags,k)
    &&& if rc>=0 {value.2.is_ok() && value.2.unwrap()==rc}
        else {value.2.is_err() && value.2.unwrap_err()==
            (if rc==i32::MIN {i32::MAX as int} else {-(rc as int)})}
}

spec fn delivered<F,B>(initial:Seq<Option<Entry<FlightRight<Frozen<F,B>>>>>,image:Seq<Frozen<F,B>>,
        tags:Seq<u64>,codes:Seq<i32>,values:Seq<(F,B,Result<usize,i32>)>)->bool {
    forall|k:int|0<=k<values.len() ==> receipt(initial,image,tags,codes,k,#[trigger] values[k])
}

// Bridge a typed receipt window to a failed refill. The journal contains
// exactly this wave's starts; earlier generations must survive withdrawal.
spec fn wave<F,B>(slots:Seq<Option<Entry<FlightRight<Frozen<F,B>>>>>,
    journal:Seq<u8>, epoch:u64)->bool {
    &&& forall|k:int|0<=k<journal.len() ==> {
        let i=#[trigger] journal[k] as int;
        &&& i<slots.len()
        &&& slots[i].is_some()
        &&& slots[i].unwrap().token==epoch*256+i
    }
    &&& forall|a:int,b:int| 0<=a<b<journal.len() ==> #[trigger] journal[a]!=#[trigger] journal[b]
}

fn typed_start<F,B>(slots:&mut [Option<Entry<FlightRight<Frozen<F,B>>>>],left:&mut usize,
    journal:&mut Vec<u8>,i:usize,epoch:u64,job:FlightRight<Frozen<F,B>>,
    Ghost(value):Ghost<Frozen<F,B>>,Ghost(image):Ghost<Seq<Frozen<F,B>>>)
    requires keeps_rights(old(slots)@,image),holds(job,value),owns_descriptor(value),
        i<old(slots).len()<=256,old(slots)@[i as int].is_none(),epoch<u64::MAX/256,
        *old(left)==remaining(old(slots)@,old(slots)@.len()),*old(left)<256,
        wave(old(slots)@,old(journal)@,epoch),
    ensures wave(final(slots)@,final(journal)@,epoch),
        keeps_rights(final(slots)@,image.update(i as int,value)),
        *final(left)==remaining(final(slots)@,final(slots)@.len()),*final(left)==*old(left)+1,
        final(journal)@==old(journal)@.push(i as u8),
        final(slots)@==old(slots)@.update(i as int,Some(Entry{token:(epoch*256+i) as u64,payload:job})),
{
    let token=data_tag(epoch,i).unwrap();
    active_count::install(slots,i,Entry{token,payload:job},left,journal);
    proof {
        assert(slots@.update(i as int,None) =~= old(slots)@);
        subtract_claim(slots@,i as int,slots@.len());
        assert forall|k:int|0<=k<old(journal).len() implies (#[trigger] old(journal)@[k])!=i by {}
        assert(wave(slots@,journal@,epoch));
    }
}

fn typed_failure<F,B,D:Fn(Entry<FlightRight<Frozen<F,B>>>)>(
    slots:&mut [Option<Entry<FlightRight<Frozen<F,B>>>>],journal:&[u8],pending:usize,
    epoch:u64,Ghost(image):Ghost<Seq<Frozen<F,B>>>,dispose:D)
    requires keeps_rights(old(slots)@,image),wave(old(slots)@,journal@,epoch),pending<=journal.len(),
        forall|x:Entry<FlightRight<Frozen<F,B>>>| #[trigger] dispose.requires((x,)),
    ensures keeps_rights(final(slots)@,image),
        forall|j:int|0<=j<old(slots).len() && old(slots)@[j].is_some() &&
            old(slots)@[j].unwrap().token<epoch*256 ==> #[trigger] final(slots)@[j]==old(slots)@[j],
        forall|k:int|0<=k<journal.len()-pending ==> {
            let i=#[trigger] journal@[k] as int;
            final(slots)@[i]==old(slots)@[i]
        },
        forall|k:int|journal.len()-pending<=k<journal.len() ==>
            final(slots)@[(#[trigger] journal@[k]) as int].is_none(),
{
    active_count::withdraw_pending(slots,journal,pending,dispose);
}

// The prefix length is the number of delivered values. A full window
// may be empty (e.g. an interrupted enter). A short prefix is fatal.
// The kernel must already have finished each matching operation.
fn typed_prefix<F,B>(slots:&mut [Option<Entry<FlightRight<Frozen<F,B>>>>],left:&mut usize,
    tags:&[u64],codes:&[i32],Ghost(image):Ghost<Seq<Frozen<F,B>>>)->(values:Vec<(F,B,Result<usize,i32>)>)
    requires tags.len()==codes.len(),size_of::<Frozen<F,B>>()>0,keeps_rights(old(slots)@,image),
        *old(left)==remaining(old(slots)@,old(slots)@.len()),
    ensures keeps_rights(final(slots)@,image),
        *final(left)==remaining(final(slots)@,final(slots)@.len()),
        *final(left)+values.len()==*old(left),
        values.len()<=tags.len(),
        values.len()<tags.len() ==> !live_tag(final(slots)@,tags@[values.len() as int]),
        delivered(old(slots)@,image,tags@,codes@,values@),
        forall|j:int|0<=j<old(slots).len() ==> #[trigger] final(slots)@[j]==
            if received(old(slots)@[j],j,tags@,values.len() as int) {None} else {old(slots)@[j]},
{
    let mut out=Vec::new();
    let mut k=0usize;
    while k<tags.len()
        invariant tags.len()==codes.len(),size_of::<Frozen<F,B>>()>0, old(slots).len()==image.len(), k==out.len(), k<=tags.len(),keeps_rights(slots@,image),
            *left==remaining(slots@,slots@.len()), *left+k==*old(left),
            forall|h:int|0<=h<out@.len() ==> receipt(old(slots)@,image,tags@,codes@,h,#[trigger] out@[h]),
            forall|j:int|0<=j<old(slots).len() ==> #[trigger] slots@[j]==
                if received(old(slots)@[j],j,tags@,k as int) {None} else {old(slots)@[j]},
        decreases tags.len()-k,
    {
        let t=tags[k];
        let ghost i=t as int%256;
        let ghost prior=slots@;
        let status=if cfg!(late_status_control) && k>0 {codes[k-1]} else {codes[k]};
        let fetched=active_descriptor(slots,left,t,status,Ghost(image));
        if fetched.is_none() {
            assert(slots@==prior);
            return out;
        }
        assert(i<prior.len());
        assert(prior[i].is_some());
        assert(i<old(slots).len());
        assert(prior[i]==old(slots)@[i]);
        let value=fetched.unwrap();
        let ghost previous=out@;
        assert(live_tag(old(slots)@,t));
        assert(!received(old(slots)@[i],i,tags@,k as int));
        assert(receipt(old(slots)@,image,tags@,codes@,k as int,value));
        out.push(value);
        proof {
            assert forall|h:int|0<=h<out@.len() implies receipt(old(slots)@,image,tags@,codes@,h,#[trigger] out@[h]) by {
                if h<k {
                    assert(out@[h]==previous[h]);
                    assert(receipt(old(slots)@,image,tags@,codes@,h,previous[h]));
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
fn disconnect_after_claim<F,B>(slots:&mut [Option<Entry<FlightRight<Frozen<F,B>>>>],
    mut left:usize,tags:&[u64],codes:&[i32],total:usize,pending:usize,pushed:bool,
    scans:&Vec<PhysicalScan>,capacity:usize,depth:usize,exited:bool,
    Ghost(image):Ghost<Seq<Frozen<F,B>>>)
    ->(out:(Vec<(F,B,Result<usize,i32>)>,usize,Option<usize>))
    requires tags.len()==codes.len(),size_of::<Frozen<F,B>>()>0,image.len()==old(slots).len(),
        left==remaining(old(slots)@,old(slots)@.len()),
        old(slots).len()<=total<=depth,0<depth<=capacity,
        forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j].unwrap().token<u64::MAX
                && holds(old(slots)@[j].unwrap().payload,image[j]) && owns_descriptor(image[j]),
    ensures delivered(old(slots)@,image,tags@,codes@,out.0@),out.0.len()<=tags.len(),
    out.0.len()<tags.len() ==> {
        let t=tags@[out.0.len() as int];
        let i=t as int%256;
        !live_tag(old(slots)@,t) || received(old(slots)@[i],i,tags@,out.0.len() as int)
    },
    forall|h:int|0<=h<out.0.len() ==> {
        let i=(#[trigger] tags@[h]) as int%256;
        i<final(slots).len() && final(slots)@[i].is_none()
    },
    forall|j:int|0<=j<final(slots).len() && (#[trigger] final(slots)@[j]).is_some()
        ==> final(slots)@[j]==old(slots)@[j]
            && holds(final(slots)@[j].unwrap().payload,image[j]) && owns_descriptor(image[j]),
    out.1+(if out.2.is_some(){out.2.unwrap() as int}else{0int})==capacity,
    out.2.is_some() ==> out.2==Some(depth) && out.1==capacity-depth,
    out.2.is_none() <==> exited &&
        (forall|j:int|0<=j<final(slots).len() ==> (#[trigger] final(slots)@[j]).is_none()),
{
    let results=if cfg!(skip_live_window_control) {
        Vec::new()
    } else {
        typed_prefix(slots,&mut left,tags,codes,Ghost(image))
    };
    proof {
        if results.len()<tags.len() {
            let t=tags@[results.len() as int];
            let i=t as int%256;
            if live_tag(old(slots)@,t) {
                assert(slots@[i]!=old(slots)@[i]);
                assert(received(old(slots)@[i],i,tags@,results.len() as int));
            }
        }
    }
    assert forall|h:int|0<=h<results.len() implies {
        let i=(#[trigger] tags@[h]) as int%256;
        i<slots.len() && slots@[i].is_none()
    } by {
        let i=tags@[h] as int%256;
        assert(receipt(old(slots)@,image,tags@,codes@,h,results@[h]));
        assert(received(old(slots)@[i],i,tags@,results.len() as int));
    }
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
    (results,free,refund)
}
}

// Project the exact exposed byte slice and its owner separately from the
// backing allocation. AsRef and kernel access are outside this adapter.
mod reply {
    use vstd::prelude::*;
    include!("../src/buffer_steps.rs");
    macro_rules! checked_reply {
        ($kind:item $route:item
        pub(crate) fn checked_buffer<T: AsRef<[u8]>, E>($b:ident:T,$r:ident:Result<usize,E>,$e:ident:E)
            -> (T,Result<usize,E>) $check:block) => {
            verus! {
                fn initialized<T>(loan:&(Vec<u8>,T))->(n:usize)
                    ensures n==loan.0@.len(),
                { loan.0.len() }
                pub(super) fn checked_buffer<T,E>($b:(Vec<u8>,T),$r:Result<usize,E>,$e:E)
                    ->(out:((Vec<u8>,T),Result<usize,E>))
                    ensures out.0==$b, out.1==match $r {
                        Ok(n)=>if n<=$b.0@.len() {Ok(n)} else {Err($e)},
                        Err(e)=>Err(e),
                    },
                $check
            }
        }
    }
    buffer_steps!(checked_reply);
}

verus! {
// Kernel errno values are positive after decoding. Zero represents the
// separate InvalidData error synthesized by the driver's length check.
fn bounded_receipt<F,T>(slots:&mut [Option<Entry<FlightRight<Frozen<F,(Vec<u8>,T)>>>>],
    left:&mut usize,tag:u64,rc:i32,Ghost(image):Ghost<Seq<Frozen<F,(Vec<u8>,T)>>>)
    ->(out:Option<(F,(Vec<u8>,T),Result<usize,i32>)>)
    requires size_of::<Frozen<F,(Vec<u8>,T)>>()>0,keeps_rights(old(slots)@,image),
        *old(left)==remaining(old(slots)@,old(slots)@.len()),
    ensures keeps_rights(final(slots)@,image),
        *final(left)==remaining(final(slots)@,final(slots)@.len()),
        *final(left) as int+(if out.is_some(){1int}else{0int})==*old(left),
        out.is_some()==live_tag(old(slots)@,tag),
        final(slots)@==if out.is_some() {old(slots)@.update(tag as int%256,None)} else {old(slots)@},
        out.is_some() ==> {
            let i=tag as int%256;
            let (file,loan,result)=out.unwrap();
            &&& file==image[i].permission@.value()
            &&& loan==image[i].pair@.1
            &&& if rc<0 {
                result.is_err() && result.unwrap_err()==
                    (if rc==i32::MIN {i32::MAX as int} else {-(rc as int)})
            } else if rc>loan.0@.len() {
                result==Err::<usize,i32>(0)
            } else {
                result.is_ok() && result.unwrap()==rc && result.unwrap()<=loan.0@.len()
            }
        },
{
    let claimed=active_descriptor(slots,left,tag,rc,Ghost(image));
    let (fd,loan,status)=match claimed {Some(v)=>v,None=>return None};
    let (loan,bounded)=reply::checked_buffer(loan,status,0i32);
    let sent=if cfg!(unchecked_count_control) {status} else {bounded};
    assert(sent.is_ok() ==> sent.unwrap()<=loan.0@.len());
    Some((fd,loan,sent))
}
}
