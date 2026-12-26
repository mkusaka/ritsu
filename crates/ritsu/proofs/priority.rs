include!("wait_queue.rs");
include!("../src/channel/priority_steps.rs");

verus! {
spec fn key(priority:u8,serial:u64)->int {
    (255-priority)*18446744073709551616 + serial
}

// Each retained key encodes its own message priority and a commit that
// precedes the next serial. The bound is mathematical so a sealed queue
// can still contain the final u64 serial.
spec fn history<T>(q:Map<u128,(u8,T)>,bound:int)->bool {
    forall|p:u128| #[trigger] q.contains_key(p) ==>
        exists|s:u64| s<bound && p==#[trigger] key(q[p].0,s)
}

proof fn extend<T>(q:Map<u128,(u8,T)>,n:u64,p:u8,v:T)
    requires history(q,n as int),
    ensures history(q.insert(key(p,n) as u128,(p,v)),n+1),
{
    let k=key(p,n) as u128;
    let after=q.insert(k,(p,v));
    assert forall|j:u128| #[trigger] after.contains_key(j) implies
        exists|s:u64| s<n+1 && j==#[trigger] key(after[j].0,s) by {
        if j==k {
            assert(j==key(after[j].0,n));
        } else {
            assert(q.contains_key(j));
            let s=choose|s:u64| s<n && j==#[trigger] key(q[j].0,s);
            assert(j==key(after[j].0,s));
        }
    }
}

proof fn ordered(p:u8,s:u64,q:u8,t:u64)
    ensures (key(p,s)<key(q,t))==(p>q || (p==q && s<t)),
        (key(p,s)==key(q,t))==(p==q && s==t),
{}
}

macro_rules! checked_priority {
    (fn order($p:ident:u8,$s:ident:u64)->u128 $order:block
     fn enqueue<T>($q:ident:&mut BTreeMap<u128,(u8,T)>,$n:ident:&mut u64,$pr:ident:u8,$v:ident:T)->bool $enqueue:block) => {
        verus! {
            fn order($p:u8,$s:u64)->(out:u128)
                ensures out==key($p,$s),
            $order

            fn enqueue<T>($q:&mut BTreeMap<u128,(u8,T)>,$n:&mut u64,$pr:u8,$v:T)->(seal:bool)
                requires btree_map_wf(old($q)),history(old($q)@,*old($n) as int),
                ensures btree_map_wf(final($q)),seal==(*old($n)==u64::MAX),
                    *final($n)==if seal {*old($n) as int} else {*old($n)+1},
                    final($q)@==old($q)@.insert(key($pr,*old($n)) as u128,($pr,$v)),
                    history(final($q)@,*old($n)+1),
                    !old($q)@.contains_key(key($pr,*old($n)) as u128),
            {
                proof {extend($q@,*$n,$pr,$v);}
                $enqueue
            }
        }
    }
}
priority_steps!(checked_priority);

verus! {
fn receive<T>(q:&mut BTreeMap<u128,(u8,T)>,Ghost(bound):Ghost<int>)->(out:Option<(u128,(u8,T))>)
    requires btree_map_wf(old(q)),history(old(q)@,bound),
    ensures btree_map_wf(final(q)),history(final(q)@,bound),
        match out {
            Some((k,(priority,payload)))=>old(q)@.contains_key(k)
                && old(q)@[k]==(priority,payload) && final(q)@==old(q)@.remove(k)
                && forall|j:u128| #[trigger] final(q)@.contains_key(j) ==> priority>=final(q)@[j].0 && k<j,
            None=>old(q)@==Map::<u128,(u8,T)>::empty() && final(q)@==old(q)@,
        },
{
    let ghost before=q@;
    let out=extract(q);
    if let Some((k,(priority,_)))=&out {
        assert forall|j:u128| #[trigger] q@.contains_key(j) implies *priority>=q@[j].0 && *k<j by {
            assert(before.contains_key(j));
            assert(before.contains_key(*k));
        }
    }
    out
}
}
