// Exclusive destruction consumes the tag permission and the actual
// payload permission even after a failed consumer attempt.
include!("inline_api.rs");
verus! {
fn finish<T>(q:Slot<T>,Tracked(r):Tracked<Right<T>>)->(out:(u8,Option<T>,Tracked<ViewSeen>))
    requires owns(&q,&r),
    ensures out.1==*r.data.value(),out.0==if out.1.is_some() {1u8} else {0u8},
        out.2@@.contains(r.view),
{
    let (state,Tracked(v),Ghost(last))=q.state.into_inner(Tracked(r.state));
    proof {
        assert(r.state.hist().contains_timestamp(r.last));
        assert(r.state.hist().contains_timestamp(last));
        assert(last==r.last);
        assert(v@.contains(r.state.hist().thread_view(last)));
        orders::state_pair(r.data.value().is_some());
    }
    let value=q.data.into_inner(Tracked(r.data));
    (state,value,Tracked(v))
}

enum Outcome<T> { Rejected(T), Taken(T), Drained(T) }

fn roundtrip<T>(value:T)->(out:Outcome<T>)
    ensures match out {
        Outcome::Rejected(x)=>x==value,
        Outcome::Taken(x)=>x==value,
        Outcome::Drained(x)=>x==value,
    },
{
    let (q,Tracked(mut r),_)=slot::<T>();
    let tracked mut v=ViewSeen::new();
    if let Err(x)=q.try_push(value,Tracked(&mut r),Tracked(&mut v)) {
        let (_,rest,_)=finish(q,Tracked(r));
        assert(rest.is_none());
        return Outcome::Rejected(x);
    }
    let tracked mut consumer=ViewSeen::new();
    let taken=q.try_pop(Tracked(&mut r),Tracked(&mut consumer));
    let (_,rest,_)=finish(q,Tracked(r));
    if let Some(x)=taken {
        assert(consumer@.contains(v@));
        assert(rest.is_none());
        Outcome::Taken(x)
    } else {
        Outcome::Drained(rest.unwrap())
    }
}
}

// Each operation consumes one request and returns one response. None
// is a pop request, an empty pop response or an accepted push response.
// A final response accounts for the value consumed at destruction.
verus! {
proof fn exchange_preserves<T>(pending:Seq<Option<T>>,done:Seq<Option<T>>,
    request:Option<T>,response:Option<T>,before:Option<T>,after:Option<T>)
    requires (request==response && before==after) || (request==after && before==response),
    ensures pending.push(request).to_multiset().add(done.push(before).to_multiset())
        ==pending.to_multiset().add(done.push(response).push(after).to_multiset()),
{
    broadcast use vstd::multiset::group_multiset_axioms,vstd::seq_lib::to_multiset_build;
    assert(pending.push(request).to_multiset().add(done.push(before).to_multiset())
        =~= pending.to_multiset().add(done.push(response).push(after).to_multiset()));
}

fn run_slot<T>(requests:Vec<Option<T>>)->(responses:Vec<Option<T>>)
    requires requests.len()<usize::MAX,
    ensures responses@.to_multiset()==requests@.push(None).to_multiset(),
{
    let (q,Tracked(mut r),_)=slot::<T>();
    let mut pending=requests;
    let mut done=Vec::new();
    assert(done@==Seq::<Option<T>>::empty());
    proof {
        broadcast use vstd::multiset::group_multiset_axioms,vstd::seq_lib::to_multiset_build;
        done@.to_multiset_ensures();
        assert(done@.to_multiset() =~= vstd::multiset::Multiset::<Option<T>>::empty());
        assert(*r.data.value()==None);
        assert(pending@.to_multiset().add(done@.push(*r.data.value()).to_multiset())
            =~= requests@.push(None).to_multiset());
    }
    while pending.len()>0
        invariant
            owns(&q,&r),
            done.len()+pending.len()==requests.len(),
            pending@.to_multiset().add(done@.push(*r.data.value()).to_multiset())
                ==requests@.push(None).to_multiset(),
        decreases pending.len(),
    {
        let ghost prev=pending@;
        let request=pending.pop().unwrap();
        assert(prev==pending@.push(request));
        let ghost before=*r.data.value();
        let tracked mut view=ViewSeen::new();
        let response=match request {
            Some(x)=>match q.try_push(x,Tracked(&mut r),Tracked(&mut view)) {
                Ok(())=>None,Err(x)=>Some(x),
            },
            None=>q.try_pop(Tracked(&mut r),Tracked(&mut view)),
        };
        proof {exchange_preserves(pending@,done@,request,response,before,*r.data.value());}
        done.push(response);
    }
    let (_,rest,_)=finish(q,Tracked(r));
    done.push(rest);
    proof {
        broadcast use vstd::multiset::group_multiset_axioms;
        assert(pending@==Seq::<Option<T>>::empty());
        assert(done@.to_multiset() =~= pending@.to_multiset().add(done@.to_multiset()));
    }
    done
}
}
