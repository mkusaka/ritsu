// The sparse scan does not require an independent assumption for
// every skipped region. Derive it from the owner's physical roster.
include!("worker_scan.rs");
verus! {
spec fn region_members(used:Set<usize>,k:int)->Set<usize> {
    used.filter(|slot:usize|slot as int/56==k)
}
spec fn partition(used:Set<usize>,cap:usize,free:Seq<usize>,regions:Seq<usize>)->bool {
    &&& used.len()+free.len()==cap
    &&& cap<=regions.len()*56
    &&& forall |x:usize| #[trigger] used.contains(x)==(x<cap && !free.contains(x))
    &&& forall |k:int|0<=k<regions.len() ==> #[trigger] regions[k]==region_members(used,k).len()
}

proof fn occupied_snapshot(used:Set<usize>,cap:usize,free:Seq<usize>,regions:Seq<usize>,shard:usize)
    requires partition(used,cap,free,regions),
    ensures routes::occupied_regions(used,regions),
        roster(region_members(used,shard as int/8),shard,cap,free),
{
    assert forall|x:usize| #[trigger] used.contains(x) implies
            x as int/56 < regions.len() && 0<regions[x as int/56] by {
        let k=x as int/56;
        assert(region_members(used,k).contains(x));
        assert(region_members(used,k).len()>0);
    }
}

proof fn released_partition(used:Set<usize>,cap:usize,free:Seq<usize>,regions:Seq<usize>,id:usize)
    requires partition(used,cap,free,regions),used.contains(id),
    ensures ({
        let k=id as int/56;
        &&& k<regions.len() && regions[k]>0
        &&& partition(used.remove(id),cap,free.push(id),regions.update(k,(regions[k]-1) as usize))
    }),
{
    let k=id as int/56;
    occupied_snapshot(used,cap,free,regions,(id as int/7) as usize);
    let after=used.remove(id);
    let next=regions.update(k,(regions[k]-1) as usize);
    assert forall |x:usize| #[trigger] after.contains(x)==(x<cap && !free.push(id).contains(x)) by {
        let ext=free.push(id);
        if ext.contains(x) {
            let i=ext.index_of(x);
            if i<free.len() {assert(free[i]==x);}
        }
        if free.contains(x) {assert(ext[free.index_of(x)]==x);}
        if x==id {assert(ext[free.len() as int]==x);}
    }
    assert forall|b:int|0<=b<next.len() implies #[trigger] next[b]==region_members(after,b).len() by {
        if b==k {
            assert(region_members(used,b).contains(id));
            assert(region_members(after,b) =~= region_members(used,b).remove(id));
        } else {
            assert(region_members(after,b) =~= region_members(used,b));
        }
    }
}
}

verus! {
fn owner_scan(extent:usize,capacity:usize,last:usize,live:bool,last_draining:bool,
        cursor:usize,slot:usize,regions:&mut Vec<usize>,w:u64,cas:Result<u64,u64>,
        draining:&mut bool,free:&mut Vec<usize>,Ghost(used):Ghost<Set<usize>>,
        Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,Ghost(id):Ghost<u8>,
        Ghost(start):Ghost<ThreadView>,Ghost(end):Ghost<ThreadView>,Ghost(t):Ghost<nat>,
        Ghost(msg):Ghost<ThreadView>)->(out:(usize,bool))
    requires partition(used,capacity,old(free)@,old(regions)@),
        routes::covers(used,extent),used.contains(slot),
        cursor<extent,(live||last_draining)==used.contains(last),extent<=old(regions)@.len()*8,
        slot as int%7==id,pending_byte(f,id,i,j-1),start.contains(f.q[i].end),
        load_acquire(f.q[j-1].after,start,end,w,t,msg),
        mapped(f,j,(slot as int/7) as usize,capacity,old(free)@,*old(draining)),
        w==f.q[j].previous,cas==Ok(w),
    ensures final(free)@.no_duplicates(),!*final(draining),out.0<capacity,
        final(regions)@.len()==old(regions)@.len(),
        final(free)@==if out.1 {old(free)@.push(out.0)} else {old(free)@},
        phase::owner_service()(projected(w,id),receipt_turn(f,id,j)),
        phase::rank(receipt_turn(f,id,j))+1==phase::rank(projected(w,id)),
        (out.0==slot)==(receipt_turn(f,id,j)==Turn::Claimed),
        out.0!=slot ==> pending_byte(f,id,i,j),
        out.0==slot ==> out.1==!f.frames[j].post[id as int].selected,
        ({
            let after=if out.1 {used.remove(out.0)} else {used};
            &&& partition(after,capacity,final(free)@,final(regions)@)
            &&& routes::covers(after,extent)
            &&& routes::occupied_regions(after,final(regions)@)
            &&& out.0!=slot ==> after.contains(slot)
        }),
{
    proof {occupied_snapshot(used,capacity,free@,regions@,(slot as int/7) as usize);}
    let out=scan_win(extent,capacity,last,live,last_draining,cursor,slot,regions,w,cas,draining,
        free,Ghost(used),Ghost(f),Ghost(i),Ghost(j),Ghost(id),Ghost(start),Ghost(end),Ghost(t),Ghost(msg));
    proof {
        let b=choose|b:u8| #[trigger] selected_byte(f,j,b) && out.0==(slot as int/7)*7+b
            && out.1==!f.frames[j].post[b as int].selected;
        assert(!old(free)@.contains(out.0));
        assert(used.contains(out.0));
    }
    if out.1 {
        proof {released_partition(used,capacity,old(free)@,old(regions)@,out.0);}
        let index=routes::slot_region(out.0);
        let mut count=regions[index];
        release_region(&mut count);
        regions.set(index,count);
    }
    proof {
        let after=if out.1 {used.remove(out.0)} else {used};
        occupied_snapshot(after,capacity,free@,regions@,(slot as int/7) as usize);
    }
    out
}
}
