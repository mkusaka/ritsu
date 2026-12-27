// Routing bounds and identity are distinct. Keys can come from a
// differently sized pool and a reused slot in another generation.
include!("slab.rs");
include!("../src/shard_steps.rs");
verus! {
fn route_same(hint:usize,count:usize)->(out:usize)
    requires count>0,
    ensures out<count,out==hint%count,
{
    let index=lane(hint,count);
    route(index,count).unwrap()
}

fn lookup<T>(pool:&[usize],index:usize,key:Identity,slots:&[Cell<T>])->(out:Option<usize>)
    ensures out==if index<pool.len() && pool@[index as int]==key.0 &&
        key.1<slots.len() && slots@[key.1 as int].generation==key.2 &&
        slots@[key.1 as int].value.is_some() {Some(key.1)} else {None},
{
    match route(index,pool.len()) {
        Some(i)=>locate(slots,pool[i],key.0,key.1,key.2),
        None=>None,
    }
}

fn reject<T>(pool:&[usize],index:usize,key:Identity,slots:&[Cell<T>],Ghost(chain):Ghost<Seq<usize>>)
    requires !pool@.contains(key.0) || expired(slots@,chain,key.1,key.2),
{
    let result=lookup(pool,index,key,slots);
    if index<pool.len() {
        assert(pool@.contains(pool@[index as int]));
        reject_stale(slots,pool[index],key.0,key.1,key.2,Ghost(chain));
    }
    assert(result.is_none());
}
}
