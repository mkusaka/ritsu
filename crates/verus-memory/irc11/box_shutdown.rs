// The same macro in Transport::close seals the free mask even when
// another closer already won the ticket CAS and suspended afterwards.
include!("box_observe.rs");
include!("../src/transport_close.rs");
verus! {
fn close_once<T>(fifo:&PAtomicWeakU64,mask:&PAtomicWeakU8,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<bool,u64>)
    requires live(old(s)),fifo.loc()==old(s).b.layout.fifo,mask.loc()==old(s).b.layout.mask,
    ensures follows(*old(s),*final(s),None),final(s).b==old(s).b,
        match out {
            Ok(first)=>closing(*final(s)) && first==(old(s).word[7]<8)
                && final(s).bits==old(s).bits|128u8 && final(s).mask.last==old(s).mask.last+1,
            Err(_)=>*final(s)==*old(s),
        },
{
    let (before,_)=observe::<T>(fifo,Tracked(&*s),Tracked(&mut *vs));
    let first=if before[7]>=8 {false} else {
        match seal_tickets::<T>(fifo,before,Tracked(&mut *s),Tracked(&mut *vs)) {
            Ok(())=>true,
            Err(actual)=>return Err(actual),
        }
    };
    let state=Tracked(&mut *s);
    let view=Tracked(&mut *vs);
    let ans=close_transport!(first,bit,seal_mask::<T>(mask,bit,state,view));
    Ok(ans)
}
}
