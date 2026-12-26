// A pool allocation can be larger than the kernel-visible subrange.
// Carry both disjoint permissions through late completion.
include!("submission.rs");
use vstd::raw_ptr::PointsToRaw;
use vstd::layout::valid_layout;

mod window {
include!("alignment.rs");
include!("../src/io/window_steps.rs");
macro_rules! checked_window {
    (fn window_start($l:ident:usize,$n:ident:usize)->usize $body:block) => {
        verus! {
            fn window_start($l:usize,$n:usize)->(out:usize)
                requires $n<=$l,
                ensures out+$n==$l,
            $body
        }
    }
}
window_steps!(checked_window);
verus! {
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
