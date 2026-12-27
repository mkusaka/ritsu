// Apply the shared positional service theorem to the indexed worker deque.
include!("links.rs");
include!("support/queue_service.rs");

verus! {
spec fn jobs<T>(q:&AdmissionDeque<T>,s:Seq<usize>)->Seq<T> {
    Seq::new(s.len(),|i:int|q.cells[s[i] as int].value.unwrap())
}

fn append_job<T>(q:&mut AdmissionDeque<T>,value:T,movable:bool,
    Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>)
    requires good(old(q),s,f,m),old(q).cells.len()<usize::MAX,
    ensures good(final(q),s.push(fresh(old(q))),remaining(f),added(s,m,fresh(old(q)),movable)),
        edit(s,None,s.push(fresh(old(q)))),
        jobs(final(q),s.push(fresh(old(q))))==jobs(old(q),s).push(value),
        edit(jobs(old(q),s),None,jobs(final(q),s.push(fresh(old(q))))),
        final(q).cells[fresh(old(q)) as int].value==Some(value),
        forall|i:int| 0<=i<s.len() ==> #[trigger] final(q).cells[s[i] as int].value==old(q).cells[s[i] as int].value,
{
    submit(q,value,movable,Ghost(s),Ghost(f),Ghost(m));
    proof {
        let after=jobs(q,s.push(fresh(old(q))));
        assert forall|i:int|0<=i<s.len()+1 implies #[trigger] after[i]==jobs(old(q),s).push(value)[i] by {
            if i<s.len() {assert(q.cells[s[i] as int].value==old(q).cells[s[i] as int].value);}
        }
        assert(after =~= jobs(old(q),s).push(value));
        assert(edit(jobs(old(q),s),None,jobs(old(q),s).push(value)));
    }
}

fn dispatch<T>(q:&mut AdmissionDeque<T>,steal:bool,Ghost(s):Ghost<Seq<usize>>,
    Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>)->(v:Option<T>)
    requires good(old(q),s,f,m),
    ensures ({
        let k=selection(old(q),s,m,steal);
        if v.is_some() {
            &&& edit(s,Some(k),s.remove(k))
            &&& edit(jobs(old(q),s),Some(k),jobs(final(q),s.remove(k)))
            &&& v==Some(jobs(old(q),s)[k])
            &&& v==old(q).cells[s[k] as int].value
            &&& !steal ==> k==0
            &&& steal ==> old(q).cells[s[k] as int].movable
            &&& good(final(q),s.remove(k),seq![s[k]]+f,remaining_mobile(old(q),s,m,k))
            &&& forall|i:int|0<=i<s.len() && i!=k ==>
                #[trigger] final(q).cells[s[i] as int].value==old(q).cells[s[i] as int].value
        } else { *old(q)==*final(q) && edit(s,None,s) && (steal || s.len()==0) && !(0<=k<s.len()) }
    }),
{
    let ghost k=selection(q,s,m,steal);
    let out=receive(q,steal,Ghost(s),Ghost(f),Ghost(m));
    proof {
        if out.is_some() {
            let before=jobs(old(q),s);
            let after=jobs(q,s.remove(k));
            s.remove_ensures(k);
            before.remove_ensures(k);
            assert forall|i:int|0<=i<after.len() implies #[trigger] after[i]==before.remove(k)[i] by {
                let j=if i<k {i} else {i+1};
                assert(s.remove(k)[i]==s[j]);
                assert(q.cells[s[j] as int].value==old(q).cells[s[j] as int].value);
            }
            assert(after =~= before.remove(k));
        }
    }
    out
}
}

verus! {
// Replay a stack of commands. Some submits with the given mobility,
// None chooses the owner or thief endpoint. A limit bounds live entries
// only. The backing vector may reserve more bytes than initialized cells.
#[verifier::spinoff_prover]
fn peak_usage<T>(commands:Vec<(Option<T>,bool)>,limit:usize)
    ->(out:(AdmissionDeque<T>,usize,Vec<usize>))
    requires limit<usize::MAX,
    ensures out.0.cells.len()==out.1,out.1<=limit,out.2.len()==commands.len(),
        out.1==0 || out.2@.contains(out.1),
        forall|j:int| 0<=j<out.2.len() ==> #[trigger] out.2@[j]<=out.1,
{
    let mut pending=commands;
    let mut q=empty::<T>();
    let mut samples=Vec::<usize>::new();
    let mut peak=0usize;
    let ghost mut s=Seq::<usize>::empty();
    let ghost mut f=Seq::<usize>::empty();
    let ghost mut m=Seq::<usize>::empty();
    while pending.len()>0
        invariant good(&q,s,f,m),q.cells.len()==peak,peak<=limit<usize::MAX,
            pending.len()+samples.len()==commands.len(),
            peak==0 || samples@.contains(peak),
            forall|j:int| 0<=j<samples.len() ==> #[trigger] samples@[j]<=peak,
        decreases pending.len(),
    {
        let (offer,policy)=pending.pop().unwrap();
        if let Some(value)=offer {
            if q.len()<limit {
                let ghost id=fresh(&q);
                submit(&mut q,value,policy,Ghost(s),Ghost(f),Ghost(m));
                proof {
                    m=added(s,m,id,policy);
                    s=s.push(id);
                    f=remaining(f);
                }
            }
        } else {
            let ghost before=q;
            let ghost k=selection(&q,s,m,policy);
            let taken=receive(&mut q,policy,Ghost(s),Ghost(f),Ghost(m));
            if taken.is_some() {
                proof {
                    assert(0<=k<s.len());
                    m=remaining_mobile(&before,s,m,k);
                    f=seq![s[k]]+f;
                    s=s.remove(k);
                }
            }
        }
        let depth=q.len();
        if depth>peak {peak=depth;}
        assert(peak==q.cells.len());
        let ghost prior=samples@;
        samples.push(depth);
        proof {
            if peak>0 {
                if peak==depth {
                    assert(samples@[prior.len() as int]==peak);
                } else {
                    assert(prior.contains(peak));
                    let j=prior.index_of(peak);
                    assert(samples@[j]==peak);
                }
            }
        }
    }
    (q,peak,samples)
}
}

verus! {
// A physical index is private to this client. It is valid only while
// monitoring the selected live link, never across a subsequent reuse.
#[verifier::spinoff_prover]
fn serve_link<T>(q:&mut AdmissionDeque<T>,target:usize,commands:Vec<(Option<T>,bool)>,
    Ghost(ids):Ghost<Seq<usize>>,Ghost(holes):Ghost<Seq<usize>>,
    Ghost(moves):Ghost<Seq<usize>>,Ghost(position):Ghost<int>)->(out:(T,usize))
    requires good(old(q),ids,holes,moves),0<=position<ids.len(),ids[position]==target,
    ensures old(q).cells[target as int].value==Some(out.0),out.1<=position+1,
        final(q).cells[target as int].value.is_none(),final(q).free==target,
{
    let mut turns=commands;
    assert(occupied(q,ids,position));
    assert(target<q.cells.len());
    let ghost original=q.cells[target as int].value;
    let ghost mut s=ids;
    let ghost mut f=holes;
    let ghost mut m=moves;
    let ghost mut pos=position;
    let mut owners=0usize;
    loop
        invariant good(q,s,f,m),0<=pos<s.len(),s[pos]==target,
            target<old(q).cells.len(),target<q.cells.len(),
            original==old(q).cells[target as int].value,
            q.cells[target as int].value==original,
            owners+pos<=position,position<usize::MAX,
        decreases turns.len(),pos,
    {
        let (offer,mobile_or_steal)=if turns.len()>0 {
            turns.pop().unwrap()
        } else {(None,false)};
        if let Some(value)=offer {
            if q.cells.len()<usize::MAX {
                let ghost id=fresh(q);
                submit(q,value,mobile_or_steal,Ghost(s),Ghost(f),Ghost(m));
                assert(occupied(q,s.push(id),pos));
                assert(q.cells[s[pos] as int].value==original);
                proof {
                    m=added(s,m,id,mobile_or_steal);
                    s=s.push(id);
                    f=remaining(f);
                }
            }
        } else {
            let steal=mobile_or_steal;
            let id=if steal {q.newest} else {q.head};
            let ghost before=*q;
            let ghost k=selection(q,s,m,steal);
            proof {
                assert(occupied(q,s,pos));
                if steal && m.len()>0 {
                    assert(mobile(q,s,m,m.len()-1));
                    assert(0<=k<s.len() && s[k]==id);
                } else if !steal {
                    assert(k==0 && s[0]==id);
                } else {
                    assert(k<0 && id==END && target<END);
                }
            }
            let taken=receive(q,steal,Ghost(s),Ghost(f),Ghost(m));
            if !steal {
                owners+=1;
            }
            if id==target {
                assert(k==pos);
                assert(taken==original);
                assert(vacant(q,seq![s[k]]+f,0));
                return (taken.unwrap(),owners);
            }
            if taken.is_some() {
                proof {
                    assert(0<=k<s.len() && k!=pos);
                    assert(q.cells[s[pos] as int].value==original);
                    s.remove_ensures(k);
                    m=remaining_mobile(&before,s,m,k);
                    f=seq![s[k]]+f;
                    s=s.remove(k);
                    if k<pos {pos=pos-1;}
                }
            }
        }
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn refill_job<T>(q:&mut AdmissionDeque<T>,steal:bool,value:T,movable:bool,
    Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>)->(out:T)
    requires good(old(q),s,f,m),old(q).cells.len()<usize::MAX,
        0<=selection(old(q),s,m,steal)<s.len(),
    ensures ({
        let k=selection(old(q),s,m,steal);
        let id=s[k];
        let rest=s.remove(k);
        let mobile=remaining_mobile(old(q),s,m,k);
        let after=rest.push(id);
        &&& out==jobs(old(q),s)[k]
        &&& good(final(q),after,f,added(rest,mobile,id,movable))
        &&& jobs(final(q),after)==jobs(old(q),s).remove(k).push(value)
        &&& final(q).cells.len()==old(q).cells.len()
        &&& final(q).cells[id as int].value==Some(value)
        &&& movable ==> selection(final(q),after,added(rest,mobile,id,movable),true)==rest.len()
    }),
{
    let ghost k=selection(q,s,m,steal);
    let ghost id=s[k];
    let ghost rest=s.remove(k);
    let ghost mobile=remaining_mobile(q,s,m,k);
    let ghost free=seq![id]+f;
    let original=dispatch(q,steal,Ghost(s),Ghost(f),Ghost(m)).unwrap();
    proof {
        assert(vacant(q,free,0));
        assert(fresh(q)==id);
        assert(remaining(free) =~= f);
        assert(q.cells.len()==old(q).cells.len());
    }
    append_job(q,value,movable,Ghost(rest),Ghost(free),Ghost(mobile));
    proof {
        let after=rest.push(id);
        assert(jobs(q,after)==jobs(old(q),s).remove(k).push(value));
        if movable {
            assert(q.newest==id);
            at_id(after,rest.len() as int);
        }
    }
    original
}
}
