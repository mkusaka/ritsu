include!("arena.rs");
include!("../src/arena_id.rs");
include!("../src/arena_lookup.rs");
use vstd::atomic::{PAtomicUsize, PermissionUsize};

macro_rules! check_lookup {
    (fn locate<T>($v:ident:&[Cell<T>],$a:ident:usize,$s:ident:usize,$i:ident:usize,$g:ident:u64)
        ->Option<usize> $body:block) => {
        verus! {
            fn locate<T>($v:&[Cell<T>],$a:usize,$s:usize,$i:usize,$g:u64)->(out:Option<usize>)
                ensures out==if $a==$s && $i<$v.len() &&
                    $v@[$i as int].generation==$g && $v@[$i as int].value.is_some() {
                    Some($i)
                } else { None },
            $body
        }
    };
}
arena_lookup!(check_lookup);
verus! {
fn reject_stale<T>(slots:&[Cell<T>],arena:usize,source:usize,index:usize,generation:u64,
    Ghost(chain):Ghost<Seq<usize>>)
    requires source!=arena || expired(slots@,chain,index,generation),
{
    let result=locate(slots,arena,source,index,generation);
    assert(result.is_none());
}

fn issue(counter:&PAtomicUsize,Tracked(perm):Tracked<&mut PermissionUsize>,seen:usize)
    ->(out:Result<Option<usize>,usize>)
    requires old(perm).id()==counter.id(), seen<=old(perm).value(),
    ensures final(perm).id()==counter.id(), final(perm).value()>=old(perm).value(),
        match out {
            Err(actual)=>actual>seen && actual==old(perm).value() && actual==final(perm).value(),
            Ok(None)=>seen==usize::MAX && final(perm).value()==usize::MAX,
            Ok(Some(id))=>id==old(perm).value() && final(perm).value()==id+1,
        },
{
    let permission=Tracked(perm);
    issue_id!(seen,next,counter.compare_exchange(permission,seen,next))
}
}
