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

verus! {
struct Paired<F,T> {
    file:PPtr<F>,
    right:Tracked<DescriptorRight<F>>,
    loan:Loan<T>,
}

spec fn intact<F,T>(pair:Paired<F,T>,file:F,loan:Loan<T>)->bool {
    &&& pair.right@.pptr()==pair.file
    &&& pair.right@.is_init()
    &&& pair.right@.value()==file
    &&& pair.loan==loan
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
                && final(storage)@.len()==*final(free)+s+(if grant.is_some(){1int}else{0int})
                && final(storage)@.len()==old(storage)@.len()+1
                && final(storage)@.drop_last()==old(storage)@
                && final(storage)@.last().len()==b.data.len()
                && forall|j:int|0<=j<b.data.len() ==> #[trigger] final(storage)@.last()@[j]==0,
        },
{
    let (fd,right)=PPtr::new(file);
    let pair=Paired{file:fd,right,loan:b};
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
    let (closed,loan)=release_descriptor(back.file,back.loan,back.right);
    let grant=cache::return_buffer(storage,loan.data,q,free,Ghost(s));
    Ok((closed,loan.owner,grant))
}
}
