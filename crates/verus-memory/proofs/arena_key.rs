include!("arena.rs");
include!("../src/arena_claim.rs");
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

// The SC projection uses the checked issue step for each native CAS.
// A swap represents arbitrary intervening allocations. The rank is the
// remaining ID space and does not depend on how many cuts were supplied.
macro_rules! project_claim {
    (fn claim_identifier(counter:&AtomicUsize)->Option<usize> {
        let mut $id:ident=counter.load(Ordering::Relaxed);
        loop {
            match issue_id!(id,next,counter.compare_exchange(id,next,Ordering::Relaxed,Ordering::Relaxed)) {
                Ok($grant:ident)=>return $answer:ident,
                Err($actual:ident)=>$current:ident=$observed:expr,
            }
        }
    }) => {
        verus! {
        fn claim_identifier(counter:&PAtomicUsize,Tracked(p):Tracked<&mut PermissionUsize>,
            cuts:&Vec<usize>)->(out:Option<usize>)
            requires old(p).id()==counter.id(),
            ensures final(p).id()==counter.id(),old(p).value()<=final(p).value(),
                match out {
                    None=>final(p).value()==usize::MAX,
                    Some(n)=>old(p).value()<=n<usize::MAX && final(p).value()==n+1,
                },
        {
            let mut $id=counter.load(Tracked(&*p));
            let mut i=0usize;
            loop
                invariant p.id()==counter.id(),p.value()==$id,old(p).value()<=$id,i<=cuts.len(),
                decreases usize::MAX-$id,
            {
                if i<cuts.len() {
                    let advanced=cuts[i];
                    if advanced>$id {
                        let _=counter.swap(Tracked(&mut *p),advanced);
                    }
                    i+=1;
                }
                match issue(counter,Tracked(&mut *p),$id) {
                    Ok($grant)=>return $answer,
                    Err($actual)=>{
                        $current=$observed;
                        assert($id==p.value());
                    }
                }
            }
        }
        }
    };
}
arena_claim!(project_claim);
