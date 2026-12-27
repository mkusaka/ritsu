// Each generated root supplies the projected native Counted methods.
// Each Vec element is an executable handle with one tracked share.
verus! {
spec fn rights<T>(handles:Seq<Counted<T>>,p:*mut Allocation<T>,pool:&Pool<T>)->bool {
    &&& linked(p,pool) && handles.len()==pool.count.value()
    &&& forall|j:int| #![trigger handles[j]] 0<=j<handles.len() ==> {
        let h=handles[j];
        h.ptr.as_ptr()==p && owns(pool,&h.ownership@)
    }
}

fn until_last<T,R,F:FnOnce(T)->R>(value:T,steps:Vec<(bool,usize,usize)>,finish:F)->(out:(R,Ghost<nat>,Ghost<nat>))
    requires size_of::<Allocation<T>>()>0,finish.requires((value,)),
    ensures finish.ensures((value,),out.0),steps.len()<=out.1@<=2*steps.len(),1<=out.2@<=3*steps.len()+1,
{
    let (p,pool,credit)=first(value);
    let first_handle=Counted{ptr:owner_pointer!(new p),ownership:credit};
    drain_existing(first_handle,pool,steps,finish)
}

#[verifier::spinoff_prover]
fn drain_existing<T,R,F:FnOnce(T)->R>(root:Counted<T>,Tracked(initial):Tracked<Pool<T>>,
    steps:Vec<(bool,usize,usize)>,finish:F)->(out:(R,Ghost<nat>,Ghost<nat>))
    requires linked(root.ptr.as_ptr(),&initial),owns(&initial,&root.ownership@),
        initial.count.value()==1,finish.requires((initial.credit.resource().value().value,)),
    ensures finish.ensures((initial.credit.resource().value().value,),out.0),
        steps.len()<=out.1@<=2*steps.len(),1<=out.2@<=3*steps.len()+1,
{
    let tracked mut pool=initial;
    let p=root.as_ptr();
    let ghost value=pool.credit.resource().value().value;
    let mut handles=Vec::<Counted<T>>::new();
    handles.push(root);
    let ghost allocation=pool.credit.resource();
    let ghost receipt=pool.free;
    let mut i=0usize;
    let ghost mut visits=0nat;
    let ghost mut spent=0nat;
    while i<steps.len() || handles.len()>1
        invariant i<=steps.len(),rights(handles@,p,&pool),
            i<=visits,visits+handles.len()<=2*i+1,spent+handles.len()<=3*i+1,
            pool.credit.resource()==allocation,pool.free==receipt,
            allocation.value().value==value,
        decreases steps.len()-i,handles.len(),
    {
        proof {visits=visits+1;}
        let (clone,k,seen)=if i<steps.len() {
            let command=steps[i];
            i+=1;
            command
        } else {(false,0usize,0usize)};
        if k<handles.len() {
            let ghost before=handles@;
            let ghost old_id=pool.credit.id();
            assert(owns(&pool,&handles@[k as int].ownership@));
            let selected=&handles[k];
            proof {selected.ownership.borrow().agree(&pool.credit);}
            let loan=selected.deref();
            assert(*loan==value);
            if clone {
                let (trial,Ghost(attempts))=selected.clone_until_quiet(seen,Tracked(&mut pool));
                assert(1<=attempts<=2);
                proof {spent=spent+attempts;}
                assert(pool.credit.id()==old_id);
                if let Some(fresh)=trial {
                    handles.push(fresh);
                }
                assert(spent+handles.len()<=3*i+1);
            } else if handles.len()>1 {
                // Move the tail to the gap before spending the chosen credit.
                let mut removed=handles.pop().unwrap();
                if k<handles.len() {
                    let slot=vstd::std_specs::vec::vec_index_mut(&mut handles,k);
                    std::mem::swap(slot,&mut removed);
                }
                assert(removed==before[k as int]);
                let witness=&handles[0];
                if k==0 {
                    assert(*witness==before[before.len()-1]);
                } else {
                    assert(*witness==before[0]);
                }
                assert(owns(&pool,&witness.ownership@));
                proof {witness.ownership.borrow().agree(&pool.credit);}
                let retained=witness.deref();
                let Tracked(rest)=removed.release(Tracked(pool),|_:T| ()).unwrap_err();
                proof {pool=rest;spent=spent+1;}
                assert(pool.count.value()==handles.len());
                let borrowed=use_ref(retained);
                assert(*borrowed==value);
            }
            assert forall|j:int| #![trigger handles@[j]] 0<=j<handles.len() implies {
                let h=handles@[j];
                h.ptr.as_ptr()==p && owns(&pool,&h.ownership@)
            } by {
                if j<before.len() {
                    if !clone && j==k && handles.len()<before.len() {
                        assert(handles@[j]==before[before.len()-1]);
                    } else {
                        assert(handles@[j]==before[j]);
                    }
                }
            }
            assert(rights(handles@,p,&pool));
        }
    }
    assert(handles.len()==1);
    assert(owns(&pool,&handles@[0].ownership@));
    let last=handles.pop().unwrap();
    (last.release(Tracked(pool),finish).unwrap(),Ghost(visits),Ghost(spent+1))
}
}
