// Start at the reverse free vector and claim a physical ticket.
// The extent may only grow while other wake debt survives.
include!("worker_partition.rs");

verus! {
proof fn initial_partition(cap:usize,free:Seq<usize>,regions:Seq<usize>)
    requires free.len()==cap,cap<=regions.len()*56,
        forall|i:int|0<=i<free.len() ==> #[trigger] free[i]==cap-1-i,
        forall|i:int|0<=i<regions.len() ==> #[trigger] regions[i]==0,
    ensures free.no_duplicates(),partition(Set::empty(),cap,free,regions),
        routes::covers(Set::empty(),0),
{
    let used=Set::<usize>::empty();
    assert forall|id:usize|id<cap implies #[trigger] free.contains(id) by {
        assert(free[cap-1-id]==id);
    }
    assert forall|i:int|0<=i<regions.len() implies #[trigger] regions[i]==region_members(used,i).len() by {
        assert(region_members(used,i) =~= used);
    }
}

proof fn claim_partition(used:Set<usize>,cap:usize,free:Seq<usize>,regions:Seq<usize>)
    requires partition(used,cap,free,regions),free.no_duplicates(),free.len()>0,free.last()<cap,
    ensures ({
        let id=free.last();
        let k=id as int/56;
        &&& k<regions.len() && regions[k]<56
        &&& partition(used.insert(id),cap,free.drop_last(),regions.update(k,(regions[k]+1) as usize))
    }),
{
    let id=free.last();
    let shard=(id as int/7) as usize;
    let k=id as int/56;
    occupied_snapshot(used,cap,free,regions,shard);
    occupy(region_members(used,k),shard,cap,free);
    let after=used.insert(id);
    let next=regions.update(k,(regions[k]+1) as usize);
    let tail=free.drop_last();
    assert(free.contains(id));
    assert forall|x:usize| #[trigger] after.contains(x)==(x<cap && !tail.contains(x)) by {
        if tail.contains(x) {assert(free[tail.index_of(x)]==x);}
        if free.contains(x) && x!=id {
            let i=free.index_of(x);
            assert(i+1<free.len());
            assert(tail[i]==x);
        }
    }
    assert forall|b:int|0<=b<next.len() implies #[trigger] next[b]==region_members(after,b).len() by {
        if b==k {
            assert(region_members(after,b) =~= region_members(used,b).insert(id));
        } else {
            assert(region_members(after,b) =~= region_members(used,b));
        }
    }
}

// The cardinality equation and physical complement leave no room
// for an out-of-range free identifier, even in the partial tail.
proof fn stack_bound(used:Set<usize>,cap:usize,free:Seq<usize>,regions:Seq<usize>,id:usize)
    requires partition(used,cap,free,regions),free.contains(id),
    ensures id<cap,
{
    let domain=Set::<usize>::range(0,cap);
    let all=used.union(free.to_set());
    vstd::set_lib::range_set_properties(0usize,cap);
    free.lemma_cardinality_of_set();
    vstd::set_lib::lemma_len_union(used,free.to_set());
    assert forall|x:usize|domain.insert(id).contains(x) implies #[trigger] all.contains(x) by {
        if !used.contains(x) {assert(free.contains(x));}
    }
    vstd::set_lib::lemma_len_subset(domain.insert(id),all);
}

fn grow_partition(cap:usize,shards:usize,extent:&mut usize,live:&mut usize,
        free:&mut Vec<usize>,regions:&mut Vec<usize>,Ghost(used):Ghost<Set<usize>>)
        ->(out:Option<(usize,usize,u8)>)
    requires partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        *old(live)+old(free)@.len()<=cap,
        routes::covers(used,*old(extent)),*old(extent)<=shards,cap<=shards as int*7,
    ensures out.is_none()==(old(free)@.len()==0),final(free)@.no_duplicates(),
        final(regions)@.len()==old(regions)@.len(),
        old(free)@.len()>0 && old(free)@.last()<*old(extent) as int*7 ==> *final(extent)==*old(extent),
        *final(live)+final(free)@.len()<=cap,*old(extent)<=*final(extent)<=shards,
        match out {
            None=>final(free)@==old(free)@ && final(regions)@==old(regions)@
                && *final(extent)==*old(extent) && *final(live)==*old(live),
            Some((id,s,b))=>id==old(free)@.last() && s as int*7+b==id && b<7
                && final(free)@==old(free)@.drop_last() && *final(live)==*old(live)+1
                && partition(used.insert(id),cap,final(free)@,final(regions)@)
                && routes::covers(used.insert(id),*final(extent))
                && routes::occupied_regions(used.insert(id),final(regions)@),
        },
{
    if free.len()==0 {return None;}
    let id=free[free.len()-1];
    let k=routes::slot_region(id);
    proof {
        assert(id==free@.last());
        assert(free@.contains(id));
        stack_bound(used,cap,free@,regions@,id);
        claim_partition(used,cap,free@,regions@);
        occupied_snapshot(used,cap,free@,regions@,(id as int/7) as usize);
    }
    let mut count=regions[k];
    let entry=reserve_slot(free,live,&mut count,cap,Ghost(region_members(used,k as int)),
        Ghost((id as int/7) as usize));
    *extent=routes::install_extent(*extent,id,shards,Ghost(used));
    regions.set(k,count);
    proof {occupied_snapshot(used.insert(id),cap,free@,regions@,(id as int/7) as usize);}
    entry
}
}

verus! {
// Both live polls and unresolved wake debt count against physical
// occupancy. Only an uncontested retirement updates the region.
fn retire_partition(cap:usize,extent:usize,live:&mut usize,free:&mut Vec<usize>,
        regions:&mut Vec<usize>,id:usize,previous:u8,Ghost(used):Ghost<Set<usize>>,
        Ghost(s):Ghost<Seat>,Ghost(t):Ghost<Seat>,Ghost(c):Ghost<Rmw<u8>>,
        Ghost(resident):Ghost<bool>)->(out:bool)
    requires safe(s,resident),between(s,t,Event::Retire(c)),previous==c.previous,
        partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        *old(live)>0,*old(live)+old(free)@.len()<=cap,
        routes::covers(used,extent),used.contains(id),
    ensures out==t.draining,out==(s.owed || resident),
        final(regions)@.len()==old(regions)@.len(),
        final(free)@.no_duplicates(),*final(live)+1==*old(live),
        *final(live)+final(free)@.len()<=cap,
        final(free)@==if out {old(free)@} else {old(free)@.push(id)},
        ({
            let after=if out {used} else {used.remove(id)};
            &&& partition(after,cap,final(free)@,final(regions)@)
            &&& routes::covers(after,extent)
            &&& routes::occupied_regions(after,final(regions)@)
            &&& after.contains(id)==out
        }),
{
    let k=routes::slot_region(id);
    let (shard,_)=routes::locate(id);
    proof {
        occupied_snapshot(used,cap,free@,regions@,shard);
        assert(k==shard as int/8);
    }
    let mut count=regions[k];
    let ghost local=region_members(used,k as int);
    let waiting=guard_finish(previous,id,cap,shard,live,free,&mut count,Ghost(local),
        Ghost(s),Ghost(t),Ghost(c),Ghost(resident));
    if !waiting {
        proof {released_partition(used,cap,old(free)@,old(regions)@,id);}
        regions.set(k,count);
    }
    proof {
        let after=if waiting {used} else {used.remove(id)};
        occupied_snapshot(after,cap,free@,regions@,shard);
    }
    waiting
}
}
