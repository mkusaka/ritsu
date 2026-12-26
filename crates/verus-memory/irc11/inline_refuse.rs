// A successful closer immediately retries admission with its own
// thread view. Even the relaxed mask load cannot expose an open slot.
include!("inline_terminal.rs");
verus! {
fn refuse<T>(q:&Inline<T>,value:T,Tracked(s):Tracked<&mut State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<T,(T,u64)>)
    requires coherent(q,old(s)),
    ensures coherent(q,final(s)),final(s).table==old(s).table,
        match out {
            Ok(x)=>x==value && final(s).bits>=128 && final(s).bytes[7]>=8,
            Err((x,_))=>x==value && *final(s)==*old(s),
        },
{
    if let Err(actual)=close_once(q,Tracked(&mut *s),Tracked(&mut *vs)) {
        return Err((value,actual));
    }
    let ghost closed=*s;
    let (bits,Ghost(t),result)=stage(q,value,Tracked(&mut *s),Tracked(&mut *vs));
    assert(t==closed.mask.last);
    assert(bits==closed.bits);
    match result {
        Admission::Unavailable(x)=>Ok(x),
        _=>{assert(false);unreachable!()},
    }
}
}
