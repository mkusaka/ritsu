// The slot lookup and stale-key rejection are shared across memory models.
include!("../../src/arena_lookup.rs");
verus! {
fn reject_stale<T>(slots:&[Cell<T>],arena:usize,source:usize,index:usize,generation:u64,
    Ghost(chain):Ghost<Seq<usize>>)
    requires source!=arena || expired(slots@,chain,index,generation),
{
    let result=locate(slots,arena,source,index,generation);
    assert(result.is_none());
}
}
