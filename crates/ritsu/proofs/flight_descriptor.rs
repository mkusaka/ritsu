// Keep the descriptor permission in the very same frozen allocation
// as the disconnected loan. The syscall and Drop adapters are trusted.
include!("pooled_recovery.rs");
include!("../src/position_steps.rs");
use vstd::simple_pptr::{PPtr,PointsTo as DescriptorRight};

macro_rules! descriptor_check {
    ($attach:item
     pub(crate) fn release_descriptor<F,B>($file:ident:F,$buffer:ident:B)->B {
        drop($close:ident);
        $ret:ident
    }) => {
        verus! {
            fn release_descriptor<F,B>($file:PPtr<F>,$buffer:B,Tracked(p):Tracked<DescriptorRight<F>>)
                ->(out:(F,B))
                requires p.pptr()==$file,p.is_init(),
                ensures out==(p.value(),$buffer),
            {
                let value=$close.into_inner(Tracked(p));
                (value,$ret)
            }
        }
    };
}
position_steps!(descriptor_check);

use std::mem::ManuallyDrop;
macro_rules! checked_pair {
    (fn hold_pair<F,B>($f:ident:F,$b:ident:B)->ManuallyDrop<(F,B)> $hold:block
     fn thaw_pair<F,B>($d:ident:ManuallyDrop<(F,B)>)->(F,B) $thaw:block) => {
        verus! {
            fn hold_pair<F,B>($f:F,$b:B)->(out:ManuallyDrop<(F,B)>)
                ensures out@==($f,$b),
            $hold
            fn thaw_pair<F,B>($d:ManuallyDrop<(F,B)>)->(out:(F,B))
                ensures out==$d@,
            $thaw
        }
    };
}
flight_pair!(checked_pair);

verus! {
struct Paired<F,T> {
    data:ManuallyDrop<(PPtr<F>,Loan<T>)>,
    right:Tracked<DescriptorRight<F>>,
}

spec fn intact<F,T>(pair:Paired<F,T>,file:F,loan:Loan<T>)->bool {
    &&& pair.right@.pptr()==pair.data@.0
    &&& pair.right@.is_init()
    &&& pair.right@.value()==file
    &&& pair.data@.1==loan
}

fn retire<F,T,W>(file:F,b:Loan<T>,n:usize,pending:usize,id:u64,
    submitted:bool,events:Vec<(u64,i32)>,storage:&mut Vec<Vec<u8>>,
    q:&mut BTreeMap<u128,W>,free:&mut usize,Ghost(s):Ghost<nat>)
    ->(out:Result<(F,T,Option<(u128,W)>),FlightRight<Paired<F,T>>>)
    requires size_of::<Paired<F,T>>() > 0,
        id<u64::MAX,id%256<n<=256,old(storage).len()<usize::MAX,
        btree_map_wf(old(q)),old(storage)@.len()==*old(free)+s,
    ensures out.is_ok() <==> (id%256>=consumed_prefix_spec(n,pending) ||
            terminal(events@,id,pending,submitted)),
        match out {
            Err(r)=>holds(r,r.bytes@.value()) && intact(r.bytes@.value(),file,b)
                && final(storage)@==old(storage)@ && *final(free)==*old(free) && final(q)@==old(q)@,
            Ok((closed,pool,grant))=>closed==file && pool==b.owner
                && cache::granted_to_first(old(q)@,final(q)@,*old(free),*final(free),grant)
                && final(storage)@.len()==*final(free)+s+(if grant.is_some(){1int}else{0int})
                && final(storage)@.len()==old(storage)@.len()+1
                && final(storage)@.drop_last()==old(storage)@
                && final(storage)@.last().len()==b.data.len()
                && forall|j:int|0<=j<b.data.len() ==> #[trigger] final(storage)@.last()@[j]==0,
        },
{
    let (fd,right)=PPtr::new(file);
    let pair=Paired{data:hold_pair(fd,b),right};
    let ghost value=pair;
    let mut slot=Some(freeze(pair));
    let released=match withdraw(&mut slot,data_index(id),consumed_prefix(n,pending)) {
        Some(tail)=>tail,
        None=>match drain_history(slot.unwrap(),n,pending,id,submitted,events) {
            Ok(right)=>right,
            Err(live)=>return Err(live),
        },
    };
    let back=release_payload(released,Ghost(value));
    let (descriptor,buffer)=thaw_pair(back.data);
    let (closed,loan)=release_descriptor(descriptor,buffer,back.right);
    let grant=cache::return_buffer(storage,loan.data,q,free,Ghost(s));
    let notified=if cfg!(lost_pool_callback_control) {None} else {grant};
    assert(notified.is_none()==old(q)@.is_empty());
    Ok((closed,loan.owner,notified))
}
}

// Distinct descriptor permissions cannot be exchanged even when the
// two payloads and both descriptor values happen to be identical.
verus! {
fn reordered_close<F,B>(one:F,two:F,a:B,b:B)->(out:((F,B),(F,B)))
    ensures out==((two,b),(one,a)),
{
    let (first,first_right)=PPtr::new(one);
    let (second,second_right)=PPtr::new(two);
    let left=hold_pair(first,a);
    let right=hold_pair(second,b);
    let (earlier,later)=if cfg!(swap_pair_control) {(left,right)} else {(right,left)};
    let (fd,y)=thaw_pair(earlier);
    let closed=release_descriptor(fd,y,second_right);
    let (fd,x)=thaw_pair(later);
    (closed,release_descriptor(fd,x,first_right))
}
}
