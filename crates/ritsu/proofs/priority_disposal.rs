include!("priority.rs");
include!("support/failure.rs");
include!("shared/visits.rs");

verus! {

// Project consuming BTreeMap iteration by ordered removal. The key trace
// distinguishes equal payloads and proves exact coverage of the old map.
fn ordered_values<W>(initial:BTreeMap<u128,W>)->(out:(Vec<W>,Ghost<Seq<u128>>))
    requires btree_map_wf(&initial),
    ensures out.1@.to_set()==initial@.dom(),
        out.0@.len()==initial@.dom().len(),out.1@.len()==out.0@.len(),
        forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==>
            initial@.contains_key(out.1@[i]) && out.0@[i]==initial@[out.1@[i]],
        forall|i:int,j:int| #![trigger out.1@[i],out.1@[j]]
            0<=i<j<out.1@.len() ==> out.1@[i]<out.1@[j],
{
    let ghost original=initial@;
    let mut remaining=initial;
    let ghost mut keys=Seq::<u128>::empty();
    let mut values=Vec::new();
    assert(keys.to_set() =~= original.dom().difference(remaining@.dom()));
    loop
        invariant
            original==initial@,btree_map_wf(&remaining),
            keys.to_set()==original.dom().difference(remaining@.dom()),
            keys.len()==values@.len(),
            values@.len()+remaining@.dom().len()==original.dom().len(),
            forall|k:u128| #[trigger] remaining@.contains_key(k) ==>
                original.contains_key(k) && original[k]==remaining@[k],
            forall|i:int| #![trigger keys[i]] 0<=i<keys.len() ==>
                original.contains_key(keys[i]) && values@[i]==original[keys[i]],
            forall|i:int,j:int| #![trigger keys[i],keys[j]] 0<=i<j<keys.len() ==> keys[i]<keys[j],
            forall|i:int,k:u128| #![trigger keys[i],remaining@.contains_key(k)]
                0<=i<keys.len() && remaining@.contains_key(k) ==> keys[i]<k,
        decreases remaining@.dom().len(),
    {
        let ghost before=remaining@;
        match extract(&mut remaining) {
            Some((id,value))=>{
                assert(original[id]==before[id]);
                values.push(value);
                proof {
                    let prior=keys;
                    keys=prior.push(id);
                    prior.lemma_push_to_set_commute(id);
                    assert(keys.to_set() =~= original.dom().difference(remaining@.dom()));
                    assert(remaining@.dom() =~= before.dom().remove(id));
                    assert(remaining@.dom().len()+1==before.dom().len());
                    assert forall|i:int,k:u128| #![trigger keys[i],remaining@.contains_key(k)]
                        0<=i<keys.len() && remaining@.contains_key(k) implies keys[i]<k by {
                        assert(before.contains_key(k) && id<k);
                        if i<prior.len() {assert(prior[i]<k);}
                    }
                }
            }
            None=>{
                assert(before.dom() =~= Set::empty());
                assert(keys.to_set() =~= original.dom());
                return (values,Ghost(keys));
            }
        }
    }
}

fn retire_priority<T,F,R:Fn((u8,T))->Outcome<F>,D:Fn(F)>(
    q:&mut BTreeMap<u128,(u8,T)>,run:R,dispose:D,
) -> (out:(Option<F>,Ghost<Seq<Outcome<F>>>,Ghost<Seq<u128>>))
    requires btree_map_wf(old(q)),
        forall|v:(u8,T)| #[trigger] run.requires((v,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures btree_map_wf(final(q)),final(q)@==Map::<u128,(u8,T)>::empty(),
        out.2@.to_set()==old(q)@.dom(),
        out.2@.len()==out.1@.len(),out.1@.len()==old(q)@.dom().len(),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        forall|i:int,j:int| #![trigger out.2@[i],out.2@[j]]
            0<=i<j<out.2@.len() ==> out.2@[i]<out.2@[j],
        forall|i:int| #![trigger out.2@[i]] 0<=i<out.2@.len() ==>
            old(q)@.contains_key(out.2@[i]) && run.ensures((old(q)@[out.2@[i]],),out.1@[i]),
{
    let batch=detach(q);
    let (items,keys)=ordered_values(batch);
    let (fault,log)=visit_all(items,run,dispose);
    proof {
        earliest(log@);
        assert forall|i:int| #![trigger keys@[i]] 0<=i<keys@.len() implies
            old(q)@.contains_key(keys@[i]) && run.ensures((old(q)@[keys@[i]],),log@[i]) by {
            assert(items@[i]==old(q)@[keys@[i]]);
            assert(run.ensures((items@[i],),log@[i]));
        }
    }
    (fault,log,keys)
}
}
