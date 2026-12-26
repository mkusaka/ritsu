// Admission uses the actual free stack and an exactly sized regional
// projection. This includes the first publication into a fresh FIFO.
include!("worker_poll.rs");
macro_rules! check_admit {
    (fn admit($free:ident:&mut Vec<usize>)->Option<usize> $admit:block
        $finish:item $drain:item) => {
        verus! {
            fn admit($free:&mut Vec<usize>)->(out:Option<usize>)
                ensures old($free)@.len()==0 ==> out.is_none() && final($free)@==old($free)@,
                    old($free)@.len()>0 ==> out==Some(old($free)@.last())
                        && final($free)@==old($free)@.drop_last(),
            $admit
        }
    };
}
owner_steps!(check_admit);
macro_rules! count_claim {
    (fn claim_region($r:ident:&mut usize) $claim:block $release:item $skip:item) => {
        verus! {
            fn claim_region($r:&mut usize)
                requires *old($r)<56,
                ensures *final($r)==*old($r)+1,
            { if cfg!(ignored_claim_control) {return;} $claim }
        }
    };
}
region_steps!(count_claim);

verus! {
proof fn spare_capacity(set:Set<usize>,shard:usize,capacity:usize,free:Seq<usize>,id:usize)
    requires roster(set,shard,capacity,free),id<capacity,free.contains(id),
        id as int/56==shard as int/8,
    ensures !set.contains(id),set.len()<56,
{
    let low=(shard as int/8*56) as usize;
    let high=if low+56<capacity {(low+56) as usize} else {capacity};
    let domain=Set::<usize>::range(low,high);
    vstd::set_lib::range_set_properties(low,high);
    assert(low<=id<high);
    assert(domain.len()<=56);
    assert forall|k:usize|set.insert(id).contains(k) implies #[trigger] domain.contains(k) by {
        assert(low<=k<high);
    }
    vstd::set_lib::lemma_len_subset(set.insert(id),domain);
}

proof fn occupy(set:Set<usize>,shard:usize,capacity:usize,free:Seq<usize>)
    requires roster(set,shard,capacity,free),free.len()>0,free.no_duplicates(),
        free.last()<capacity,free.last() as int/56==shard as int/8,
    ensures roster(set.insert(free.last()),shard,capacity,free.drop_last()),
        free.drop_last().no_duplicates(),!free.drop_last().contains(free.last()),
        set.len()<56,!set.contains(free.last()),
{
    let id=free.last();
    let tail=free.drop_last();
    assert(free.contains(id));
    spare_capacity(set,shard,capacity,free,id);
    assert forall|a:int,b:int|0<=a<b<tail.len() implies tail[a]!=tail[b] by {
        assert(free[a]!=free[b]);
    }
    if tail.contains(id) {
        let i=tail.index_of(id);
        assert(free[i]!=free[free.len()-1]);
    }
    assert forall|x:usize| #[trigger] set.insert(id).contains(x)==member(x,shard,capacity,tail) by {
        if tail.contains(x) {assert(free[tail.index_of(x)]==x);}
        if free.contains(x) && x!=id {
            let k=free.index_of(x);
            assert(k+1<free.len());
            assert(tail[k]==x);
        }
    }
}

fn reserve_slot(free:&mut Vec<usize>,live:&mut usize,count:&mut usize,
        capacity:usize,Ghost(set):Ghost<Set<usize>>,Ghost(shard):Ghost<usize>)
        ->(out:Option<(usize,usize,u8)>)
    requires old(free)@.no_duplicates(),*old(live)+old(free)@.len()<=capacity,
        roster(set,shard,capacity,old(free)@),set.len()==*old(count),
        old(free)@.len()>0 ==> old(free)@.last()<capacity && old(free)@.last() as int/7==shard,
    ensures out.is_none()==(old(free)@.len()==0),final(free)@.no_duplicates(),
        *final(live)+final(free)@.len()<=capacity,
        match out {
            None=>final(free)@==old(free)@ && *final(count)==*old(count) && *final(live)==*old(live),
            Some((id,s,b))=>s==shard && b<7 && s as int*7+b==id && id<capacity
                && !final(free)@.contains(id) && id==old(free)@.last()
                && final(free)@==old(free)@.drop_last()
                && roster(set.insert(id),shard,capacity,final(free)@)
                && set.insert(id).len()==*final(count) && *final(live)==*old(live)+1,
        },
{
    let Some(id)=admit(free) else {return None;};
    let (s,b)=routes::locate(id);
    proof {occupy(set,shard,capacity,old(free)@);}
    *live+=1;
    claim_region(count);
    Some((id,s,b))
}
}

verus! {
// A new FIFO has no preceding entry from which to derive spare space.
struct First {
    put:Rmw<u64>,
    gate:Rmw<u8>,
    init:ThreadView,
    start:ThreadView,
    end:ThreadView,
    msg:ThreadView,
    ts:nat,
}
spec fn first(a:First,current:u64,id:u8)->bool {
    &&& a.put.before.hist().is_singleton(a.put.op.load_timestamp,(0u64,a.init))
    &&& load_acquire(a.put.before,a.start,a.end,current,a.ts,a.msg)
    &&& valid(a.gate) && signal(a.gate) && a.gate.previous==IDLE
    &&& a.start.contains(a.gate.end) && a.put.start.contains(a.end)
    &&& valid(a.put) && a.put.order==commit() && a.put.previous==current
    &&& a.put.next==bytes::planned(current,id)
}

fn fresh_word(current:u64,id:u8,cas:Result<u64,u64>,Ghost(a):Ghost<First>)
        ->(out:Result<(),SendError>)
    requires first(a,current,id),id<7,cas==Ok(current),
    ensures out.is_ok(),rows(a.put.next)==seq![id],a.put.end.contains(a.gate.end),
        publishes(a.gate.previous),a.gate.next==QUEUED,
{
    proof {
        assert(current==0);
        bytes::zero_header();
        spec_u64_to_le_bytes_to_open(0);
        assert(rows(current).len()==0);
        ThreadView::contains_trans(a.end,a.start,a.gate.end);
        ThreadView::contains_trans(a.put.start,a.end,a.gate.end);
        assert((0u8|1u8)==1u8) by(bit_vector);
    }
    let next=bytes::candidate(current,id);
    assert(next!=current);
    let reply=commit_send(current,id,Some(cas),Ghost(Some(a.put)),Ghost(a.gate.end));
    assert(rows(a.put.next) =~= seq![id]);
    reply
}

fn install_first(free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,cas:Result<u64,u64>,Ghost(set):Ghost<Set<usize>>,Ghost(a):Ghost<First>,
        Ghost(shard):Ghost<usize>,Ghost(byte):Ghost<u8>)->(out:Result<(),SendError>)
    requires old(free)@.no_duplicates(),*old(live)+old(free)@.len()<=capacity,
        roster(set,shard,capacity,old(free)@),set.len()==*old(count),
        old(free)@.len()>0,old(free)@.last()<capacity,
        old(free)@.last()==shard as int*7+byte,byte<7,
        first(a,current,byte),cas==Ok(current),
    ensures out.is_ok(),rows(a.put.next)==seq![byte],a.put.end.contains(a.gate.end),
        final(free)@.no_duplicates(),!final(free)@.contains(old(free)@.last()),
        final(free)@==old(free)@.drop_last(),
        *final(live)==*old(live)+1,*final(count)==*old(count)+1,
        roster(set.insert(old(free)@.last()),shard,capacity,final(free)@),
{
    let (_,s,b)=reserve_slot(free,live,count,capacity,Ghost(set),Ghost(shard)).unwrap();
    proof {assert(s==shard && b==byte);}
    fresh_word(current,b,cas,Ghost(a))
}
}
