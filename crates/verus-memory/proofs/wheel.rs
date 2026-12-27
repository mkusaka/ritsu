use vstd::prelude::*;
include!("../src/wheel_steps.rs");

verus! {
spec fn at(c:int, w:int, d:int) -> int {
    if d < w-c { c+d } else { d-(w-c) }
}
spec fn admitted(n:u64, t:u64, w:usize) -> bool {
    n<t && t-n<=w
}
}

verus! {
proof fn mask_select(bits:u64,lo:u64,hi:u64,i:u64)
    requires lo<64,0<hi<=64,i<64,
    ensures ((bits & (u64::MAX << lo) & (u64::MAX >> (sub(64u64, hi)))) & (1u64<<i))
        == (if lo<=i<hi {bits & (1u64<<i)} else {0u64}),
{
    assert(((bits & (u64::MAX << lo) & (u64::MAX >> (sub(64u64, hi)))) & (1u64<<i))
        == (if lo<=i<hi {bits & (1u64<<i)} else {0u64}))
        by(bit_vector) requires lo<64,0<hi<=64,i<64;
}

// For every admitted entry a scan reaches its slot exactly once iff
// due. All survivors still route to their original physical bucket.
fn scan(n:u64,t:u64,target:u64,c:usize,w:usize,i:usize)
    requires c<w,admitted(n,t,w),i<w,
{
    let old=schedule(n,t,c,w).unwrap();
    let ticks=distance(c,w,old);
    assert(n+ticks==t);
    let count=visits(n,target,w);
    let probe=bucket(c,w,i);
    let (end,wrap)=ranges(c,w,count);
    assert((c<=old<end || old<wrap) == (t<=target));
    assert((probe==old) == (i==t-n-1));
    assert((t<=target) == (t-n-1<count));
    let next=bucket(c,w,count);
    if t>target {
        let now=if target>n {target} else {n};
        let kept=schedule(now,t,next,w).unwrap();
        assert(kept==old);
    }
}
}
fn main() {}

verus! {

// Old near entries are drained first. A due overflow entry cannot
// overtake one of them. A promoted bucket cannot overwrite a survivor.
fn move_far(old:u64,now:u64,near:u64,far:u64,c:usize,w:usize)
    requires c<w,old<=now,admitted(old,near,w),far>old,far-old>w,
{
    let slot=schedule(old,near,c,w).unwrap();
    let cursor=bucket(c,w,visits(old,now,w));
    match migration(now,far,cursor,w) {
        Migration::Due=>{assert(near<far && near<=now);}
        Migration::Later=>{assert(far-now>w);}
        Migration::Near(i)=>{
            let ticks=distance(cursor,w,i);
            assert(now+ticks==far);
            if near>now {
                let from=distance(cursor,w,slot);
                assert(now+from==near);
                assert(i!=slot);
            }
        }
    }
}
}
