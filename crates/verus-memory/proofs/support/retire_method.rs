// Generated with the production ConcurrentSlab::retire body. The
// permission pair belongs to the requested entry when it is open.
verus! {
spec fn active_key(a:&Arena<Resident<PAtomicUsize>>,key:Key)->bool {
    valid_key(a,key) && !a.slots@[key.index as int].value.unwrap().retired
}

#[verifier::spinoff_prover]
fn retire_method(table:&mut Arena<Resident<PAtomicUsize>>,key:Key,
    Tracked(g):Tracked<&mut Groups>,admission:&mut Option<Tracked<Group>>,
    sink:&mut Option<Resident<PAtomicUsize>>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)->(out:bool)
    requires consistent(old(table),chain,active),old(sink).is_none(),
        active_key(old(table),key) ==> {
            let entry=old(table).slots@[key.index as int].value.unwrap();
            &&& live(&entry.node,old(g)) && old(g).count.value()>0
            &&& old(g).key==(key.arena,key.index,key.generation)
            &&& old(admission).is_some() && held(old(g),&old(admission).unwrap()@)
            &&& old(admission).unwrap()@.key()==0 && admitted(old(g))
        },
    ensures out==active_key(old(table),key),final(table).id==old(table).id,
        !out ==> {
            &&& *final(g)==*old(g) && *final(admission)==*old(admission) && final(sink).is_none()
            &&& final(table).slots@==old(table).slots@ && final(table).free==old(table).free
            &&& final(table).len==old(table).len
        },
        out ==> {
            let node=old(table).slots@[key.index as int].value.unwrap().node;
            &&& live(&node,final(g)) && final(g).key==old(g).key && !admitted(final(g))
            &&& final(g).count.value()+1==old(g).count.value()
            &&& final(admission).is_none() && !active_key(final(table),key)
            &&& if old(g).count.value()==1 {
                let after=recycle(chain,key.index,key.generation);
                &&& final(sink).is_some() && final(sink).unwrap().node==node && final(sink).unwrap().retired
                &&& consistent(final(table),after,active.remove(key.index))
                &&& expired(final(table).slots@,after,key.index,key.generation)
                &&& final(table).len+1==old(table).len
            } else {
                &&& final(sink).is_none() && valid_key(final(table),key)
                &&& final(table).slots@[key.index as int].value.unwrap().node==node
                &&& consistent(final(table),chain,active) && final(table).len==old(table).len
            }
        },
{
    NATIVE_RETIRE_BODY
}
}
