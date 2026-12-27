// Production Claim::drop releases one logical group before acquiring
// the table. The surviving physical lease protects the node throughout.
verus! {
#[verifier::spinoff_prover]
fn drop_claim<T>(arena:&mut Arena<Resident<T>>,counter:&PAtomicUsize,key:Key,
    Tracked(g):Tracked<&mut Groups>,ticket:Tracked<Group>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)->(out:Option<T>)
    requires consistent(old(arena),chain,active),valid_key(old(arena),key),
        live(counter,old(g)),held(old(g),&ticket@),ticket@.key()!=0,
        old(g).key==(key.arena,key.index,key.generation),old(g).count.value()>0,
        old(g).count.value()==1 ==> old(arena).slots@[key.index as int].value.unwrap().retired,
    ensures live(counter,final(g)),final(g).key==old(g).key,
        final(g).auth.id()==old(g).auth.id(),final(g).count.value()+1==old(g).count.value(),
        admitted(final(g))==admitted(old(g)),final(arena).id==old(arena).id,
        final(arena).slots.len()==old(arena).slots.len(),
        forall|i:int| 0<=i<old(arena).slots.len() && i!=key.index ==>
            #[trigger] final(arena).slots@[i]==old(arena).slots@[i],
        if old(g).count.value()==1 {
            let after=recycle(chain,key.index,key.generation);
            &&& out==Some(old(arena).slots@[key.index as int].value.unwrap().node)
            &&& consistent(final(arena),after,active.remove(key.index))
            &&& final(arena).len+1==old(arena).len
            &&& expired(final(arena).slots@,after,key.index,key.generation)
            &&& forall|i:usize,generation:u64| #[trigger] expired(old(arena).slots@,chain,i,generation) ==>
                expired(final(arena).slots@,after,i,generation)
        } else {out.is_none() && *final(arena)==*old(arena)},
{
    let ghost mut locked=false;
    NATIVE_CLAIM_DROP
    assert(!locked);
    None
}
}
