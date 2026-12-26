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
