// A no-work response is justified at the historical Acquire observation.
// Only a current CAS winner can return a transferable cell lease.
include!("box_admit.rs");
verus! {
fn poll_once<T>(fifo:&PAtomicWeakU64,peer:bool,oldest:bool,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(Ghost<nat>,[u8;8],Result<Option<([u8;8],u8,Tracked<Lease>)>,u64>))
    requires live(old(s)),fifo.loc()==old(s).b.layout.fifo,
    ensures old(s).fifo.base<=out.0@<=old(s).fifo.last,
        final(s).b.cells==old(s).b.cells,
        old(s).fifo.p.hist().get(out.0@).unwrap().0==spec_u64_from_le_bytes(out.1@),
        match out.2 {
            Ok(Some((after,id,t)))=>{
                &&& follows(*old(s),*final(s),Some(id))
                &&& old(s).word==out.1 && final(s).word==after
                &&& old(s).b.ledger.auth@[id]==Phase::Published
                &&& held(&final(s).b.ledger,&t@,id,Phase::Claimed)
                &&& peer ==> packed::movable(out.1,oldest,id)
                &&& match final(s).b.edges[id] {
                    Edge::Taking(c)=>c.end==final(vs)@ && c.after==final(s).fifo.p,
                    _=>false,
                }
            },
            Ok(None)=>packed::idle(out.1,peer) && *final(s)==*old(s),
            Err(actual)=>actual!=spec_u64_from_le_bytes(out.1@) && *final(s)==*old(s),
        },
{
    let (before,t)=observe::<T>(fifo,Tracked(&*s),Tracked(&mut *vs));
    let result=receive_slot::<T>(fifo,before,peer,oldest,Tracked(s),Tracked(vs));
    proof {if let Ok(None)=&result {assert(packed::idle(before,peer));}}
    (t,before,result)
}
}
