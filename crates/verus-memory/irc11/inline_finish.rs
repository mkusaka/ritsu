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
