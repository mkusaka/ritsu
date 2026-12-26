// A pool allocation can be larger than the kernel-visible subrange.
// Carry both disjoint permissions through late completion.
include!("submission.rs");
use vstd::raw_ptr::PointsToRaw;
use vstd::layout::valid_layout;

mod window {
include!("alignment.rs");
include!("../src/io/window_steps.rs");
macro_rules! checked_window {
    (fn window_start($l:ident:usize,$n:ident:usize)->usize $body:block
     fn exposed($x:ident:&[u8],$len:ident:usize)->&[u8] $read:block
     fn exposed_mut($y:ident:&mut [u8],$sz:ident:usize)->&mut [u8] $write:block) => {
        verus! {
            fn window_start($l:usize,$n:usize)->(out:usize)
                requires $n<=$l,
                ensures out+$n==$l,
            $body
            fn exposed($x:&[u8],$len:usize)->(out:&[u8])
                requires $len<=$x.len(),
                ensures out@==$x@.subrange($x.len()-$len,$x.len() as int),out.len()==$len,
            $read
            fn exposed_mut($y:&mut [u8],$sz:usize)->(out:&mut [u8])
                requires $sz<=old($y).len(),
                ensures out@==old($y)@.subrange(old($y).len()-$sz,old($y).len() as int),
                    out.len()==$sz,
                    final($y)@==old($y)@.subrange(0,old($y).len()-$sz)+final(out)@,
            $write
        }
    }
}
window_steps!(checked_window);
include!("../src/buffer_steps.rs");
macro_rules! window_completion {
    ($kind:item $route:item
    pub(crate) fn checked_buffer<T: AsRef<[u8]>, E>($b:ident:T,$r:ident:Result<usize,E>,$e:ident:E)
        -> (T,Result<usize,E>) $check:block) => {
        verus! {
            // The owner holds initialized padding followed by exactly
            // its pool size in initialized bytes.
            pub(super) struct Loan<T> { pub(super) data:Vec<u8>, pub(super) size:usize, pub(super) owner:T }
            fn initialized<T>(b:&Loan<T>)->(len:usize)
                requires b.size<=b.data.len(),
                ensures len==b.size,
            {
                exposed(b.data.as_slice(),b.size).len()
            }
            fn checked_buffer<T,E>($b:Loan<T>,$r:Result<usize,E>,$e:E)
                ->(out:(Loan<T>,Result<usize,E>))
                requires $b.size<=$b.data.len(),
                ensures out.0==$b, out.1==match $r {
                    Ok(n)=>if n<=$b.size {Ok(n)} else {Err($e)},
                    Err(e)=>Err(e),
                },
            $check
        }
    }
}
buffer_steps!(window_completion);
verus! {
// Project an arbitrary kernel prefix update through the actual Vec
// borrows. The unchanged suffix and alignment padding are separate.
pub(super) fn read_prefix(bytes:&mut Vec<u8>,size:usize,image:&[u8])
    requires size<=old(bytes)@.len(),image.len()<=size,
    ensures final(bytes)@.len()==old(bytes)@.len(),
        final(bytes)@==old(bytes)@.subrange(0,old(bytes)@.len()-size)
            + (image@ + old(bytes)@.subrange(old(bytes)@.len()-size+image.len(),old(bytes)@.len() as int)),
{
    let ghost start=bytes@.len()-size;
    let ghost original=bytes@;
    let current=exposed(bytes.as_slice(),size);
    let ghost observed=current@;
    {
        let body=exposed_mut(bytes.as_mut_slice(),size);
        assert(body@==observed);
        let (prefix,rest)=body.split_at_mut(image.len());
        assert(rest@ =~= original.subrange(start+image.len(),original.len() as int));
        prefix.copy_from_slice(image);
    }
    let now=exposed(bytes.as_slice(),size);
    assert(now@ =~= image@ + original.subrange(start+image.len(),original.len() as int));
}

fn return_read<T,E>(mut b:Loan<T>,image:&[u8],rc:Result<usize,E>,invalid:E)
    ->(out:(Loan<T>,Result<usize,E>))
    requires image.len()<=b.size<=b.data.len(),
    ensures out.0.owner==b.owner,out.0.size==b.size,out.0.data.len()==b.data.len(),
        out.0.data@==b.data@.subrange(0,b.data@.len()-b.size)
            + (image@ + b.data@.subrange(b.data@.len()-b.size+image.len(),b.data@.len() as int)),
        out.1==match rc {Ok(n)=>if n<=b.size {Ok(n)}else{Err(invalid)}, Err(e)=>Err(e)},
{
    read_prefix(&mut b.data,b.size,image);
    checked_buffer(b,rc,invalid)
}

pub(super) fn offset(base:usize,capacity:usize,n:usize,a:usize)->(out:usize)
    requires n>0,a>0,n+a-1<=capacity,base+capacity<=usize::MAX+1,
    ensures out+n<=capacity,base+out<=usize::MAX,(base+out)%(a as int)==0,
{
    let padding=align_start(base,a);
    let initialized=padding+n;
    let start=window_start(initialized,n);
    proof {
        lemma_add_mod_noop_right(padding as int,base as int,a as int);
        lemma_mod_self_0(a as int);
    }
    start
}
}
}

verus! {
struct Padded<const N:usize> {
    base:*mut u8,
    data:*mut [u8;N],
    bytes:Tracked<PointsTo<[u8;N]>>,
    spare:Tracked<PointsToRaw>,
    free:Tracked<Dealloc>,
}
spec fn owns<const N:usize>(p:Padded<N>,cap:usize,a:usize,image:[u8;N])->bool {
    let b=p.base.addr() as int;
    let d=p.data.addr() as int;
    &&& b<=d && d+N<=b+cap && d%(a as int)==0
    &&& p.bytes@.ptr()==p.data && p.bytes@.is_init() && p.bytes@.value()==image
    &&& p.free@.addr()==b && p.free@.align()==1 && p.free@.size()==cap
    &&& p.spare@.dom()==Set::range(b,b+cap).difference(Set::range(d,d+N))
    &&& p.free@.provenance()==p.spare@.provenance()
    &&& p.base@.provenance==p.spare@.provenance()
    &&& p.data@.provenance==p.spare@.provenance()
}

fn create<const N:usize>(cap:usize,a:usize,image:[u8;N])->(p:Padded<N>)
    requires a>0,0<N,N+a-1<=cap,valid_layout(cap,1),
        size_of::<[u8;N]>()==N,align_of::<[u8;N]>()==1,
    ensures owns(p,cap,a,image),
{
    let (base,Tracked(raw),Tracked(free))=allocate(cap,1);
    let offset=window::offset(base.addr(),cap,N,a);
    let d=base.addr()+offset;
    let data=base.with_addr(d) as *mut [u8;N];
    let ghost visible=Set::range(d as int,d+N);
    assert(visible.subset_of(raw.dom()));
    let tracked (body,spare)=raw.split(visible);
    let tracked mut bytes=body.into_typed::<[u8;N]>(d);
    ptr_mut_write(data,Tracked(&mut bytes),image);
    Padded{base,data,bytes:Tracked(bytes),spare:Tracked(spare),free:Tracked(free)}
}

fn dispose<const N:usize>(p:Padded<N>,cap:usize,Ghost(a):Ghost<usize>,Ghost(v):Ghost<[u8;N]>)
    ->(out:[u8;N])
    requires owns(p,cap,a,v),size_of::<[u8;N]>()==N,
    ensures out==v,
{
    let Padded{base,data,bytes:Tracked(mut bytes),spare:Tracked(spare),free:Tracked(free)}=p;
    let value=ptr_mut_read(data,Tracked(&mut bytes));
    let tracked full=bytes.into_raw().join(spare);
    assert(full.dom() =~= Set::range(base.addr() as int,base.addr()+cap));
    deallocate(base,cap,1,Tracked(full),Tracked(free));
    value
}
}

verus! {
// Neither the padding nor extra allocator capacity enters the SQE.
// Loss without a witness preserves the same aligned payload and spare.
fn recover_window<const N:usize>(p:Padded<N>,cap:usize,a:usize,v:[u8;N],image:[u8;N],
    changed:usize,write:bool,offset:u64,token:u64,n:usize,pending:usize,
    armed:bool,events:Vec<(u64,i32)>)->(out:Result<[u8;N],Padded<N>>)
    requires owns(p,cap,a,v),a>0,0<N<=i32::MAX,size_of::<[u8;N]>()==N,
        offset<=i64::MAX,token<u64::MAX,token%256<n<=256,changed<=N,
        forall|i:int| changed<=i<N ==> #[trigger] image[i]==v[i],
    ensures out.is_ok() <==> (token%256>=consumed_prefix_spec(n,pending)
            || terminal(events@,token,pending,armed)),
        match out {
            Ok(bytes)=>bytes==(if write || token%256>=consumed_prefix_spec(n,pending) {v} else {image}),
            Err(r)=>r.base==p.base && r.data==p.data && owns(r,cap,a,if write {v} else {image}),
        },
        match out {Ok(bytes)=>forall|i:int| changed<=i<N ==> #[trigger] bytes[i]==v[i], Err(_)=>true},
{
    let e=plan(p.data as *mut u8,N,offset,token,write).unwrap();
    assert(e.base.addr()>=p.base.addr());
    assert(e.base.addr()+e.len<=p.base.addr()+cap);
    assert(e.base@.provenance==p.free@.provenance());
    assert(e.base.addr() as int % (a as int)==0);
    let mut slot=Some(p);
    let cut=consumed_prefix(n,pending);
    if let Some(tail)=withdraw(&mut slot,data_index(e.token),cut) {
        return Ok(dispose(tail,cap,Ghost(a),Ghost(v)));
    }
    let mut live=slot.unwrap();
    if !e.write {
        ptr_mut_write(live.data,Tracked(live.bytes.borrow_mut()),image);
    }
    let ghost dirty=if write {v} else {image};
    assert(owns(live,cap,a,dirty));
    match drain_history(live,n,pending,e.token,armed,events) {
        Ok(ready)=>Ok(dispose(ready,cap,Ghost(a),Ghost(dirty))),
        Err(retained)=>Err(retained),
    }
}
}
