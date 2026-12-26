// A successful owner pop in a closed run returns a lease for the
// initial publication, which cannot still belong to final destruction.
include!("box_survivors.rs");
verus! {
fn drain_claim<T>(q:&Queue<T>,Tracked(p):Tracked<&Pointers<T>>,Tracked(m):Tracked<&mut Machine<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(r):Ghost<Run>,Ghost(s):Ghost<spec_fn(nat)->Machine<T>>,
    Ghost(i):Ghost<nat>)->(out:Result<Option<(u8,Tracked<Delivery<T>>)>,u64>)
    requires closing(s(0)),forall|j:nat| #[trigger] follows(s(j),s(j+1),(r.dispatch)(j)),
        *old(m)==s(i),capacity(old(m)),mirrors(&q.slots,*p,&old(m).b),old(m).b.layout==layout(q),
    ensures closing(*final(m)),capacity(final(m)),mirrors(&q.slots,*p,&final(m).b),
        final(m).b.layout==layout(q),
        match out {
            Ok(Some((id,d)))=>{
                &&& assigned(&final(m).b,id,&d@) && follows(*old(m),*final(m),Some(id))
                &&& kept(r,s,i,id) && d@.cell==s(0).b.cells[id]
                &&& d@.winner.end==final(vs)@
                &&& Some(d@.cell.value.unwrap().payload.body.value())==expected(&s(0).b,id)
            },
            _=>*final(m)==*old(m),
        },
{
    proof {persistent(r,s,i);}
    let out=select_delivery(&q.slots,&q.fifo,false,false,Tracked(p),Tracked(&mut *m),Tracked(vs));
    proof {
        if let Ok(Some((id,d)))=&out {
            let id=*id;
            original(r,s,i,id);
            assert(kept(r,s,i,id));
            assert(d@.cell==s(0).b.cells[id]);
        }
    }
    out
}

proof fn loses_slot<T>(r:Run,s:spec_fn(nat)->Machine<T>,id:u8,i:nat,j:nat)
    requires i<j,(r.dispatch)(i)==Some(id),
    ensures !kept(r,s,j,id),
{}
}
