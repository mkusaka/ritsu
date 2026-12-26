// Serialized actions of the shared remote worker control block.
// Slot publication and worker disarming share one lock in the runtime.
include!("rights.rs");
include!("../src/remote.rs");
macro_rules! checked_remote {
    (pub fn arm<W>($worker:ident: &mut Option<Option<W>>, $w:ident: W) -> (bool, Option<W>) $a:block
     pub fn disarm<W>($waiter:ident: &mut Option<Option<W>>) -> Option<W> $d:block
     pub fn withdraw<R, W>($slot:ident: &mut Slot<R, W>) -> Slot<R, W> $x:block
     $(#[$wc:meta])* pub fn withdraw_pair<B,R,W>($b:ident:&mut Option<Option<B>>,$p:ident:&mut Slot<R,W>)
        ->(Option<B>,Slot<R,W>) $cut:block
     $(#[$rc:meta])* pub fn resolve_pair<B,R,W>($q:ident:&mut Option<Option<B>>,$l:ident:&mut Slot<R,W>,$v:ident:R)
        ->(Option<B>,Result<Option<W>,R>) $resolve:block
     pub fn transfer_live($s:ident: &mut usize, $t:ident: &mut usize) $m:block
     pub fn release_live($n:ident: &mut usize, $cap:ident: Option<usize>) -> bool $r:block) => {
        verus! {
            fn arm<W>($worker: &mut Option<Option<W>>, $w: W) -> (out: (bool, Option<W>))
                ensures match *old($worker) {
                    Some(prev) => out == (true,prev) && *final($worker) == Some(Some($w)),
                    None => out == (false,Some($w)) && final($worker).is_none(),
                },
            $a
            fn disarm<W>($waiter: &mut Option<Option<W>>) -> (out: Option<W>)
                ensures final($waiter).is_none(),
                    out == match *old($waiter) {Some(prev) => prev, None => None},
            $d
            fn withdraw<R,W>($slot: &mut Slot<R,W>) -> (out:Slot<R,W>)
                ensures out == *old($slot), *final($slot) == Slot::<R,W>::Taken,
            $x
            fn withdraw_pair<B,R,W>($b:&mut Option<Option<B>>,$p:&mut Slot<R,W>)
                    ->(out:(Option<B>,Slot<R,W>))
                ensures final($b).is_none(),*final($p)==Slot::<R,W>::Taken,
                    out.0==match *old($b) {Some(w)=>w,None=>None},
                    out.1==*old($p),
            $cut
            fn resolve_pair<B,R,W>($q:&mut Option<Option<B>>,$l:&mut Slot<R,W>,$v:R)
                    ->(out:(Option<B>,Result<Option<W>,R>))
                ensures final($q).is_none(),
                    out.0==match *old($q) {Some(w)=>w,None=>None},
                    finished(*old($l),$v,*final($l),out.1),
            $resolve
            fn transfer_live($s: &mut usize, $t: &mut usize)
                requires *old($s) > 0, *old($t) < usize::MAX,
                ensures *final($s) + 1 == *old($s), *final($t) == *old($t) + 1,
            $m
            fn release_live($n: &mut usize, $cap: Option<usize>) -> (out:bool)
                requires *old($n) > 0,
                ensures *final($n) + 1 == *old($n), out == ($cap == Some(*old($n))),
            $r
        }
    }
}
remote_steps!(checked_remote);
verus! {
// The source can refill immediately. Another live destination task can
// finish before this one. Neither changes the stolen task's release owner.
// A cancellation can win before the poll or race a ready in-flight poll.
// A withdrawn join returns the payload for destruction on the owner.
pub fn stolen_resolution<T>(value:T, source:usize, destination:usize, cap:usize,
                           peer_finishes:bool, early:bool, late:bool, abandoned:bool)
    -> (out:(usize,usize,Option<T>,Option<T>))
    requires 0 < source <= cap, destination < cap, peer_finishes ==> destination > 0,
    ensures out.0 == source,
            out.1 + (if peer_finishes {1int} else {0int}) == destination,
            out.2 == (if early || abandoned {None} else {Some(value)}),
            out.3 == (if !early && abandoned {Some(value)} else {None}),
{
    let mut src = source;
    let mut dst = destination;
    transfer_live(&mut src, &mut dst);
    src += 1;
    let mut worker = Some(None::<u8>);
    let mut reply = Slot::<Option<T>,u8>::Waiting(Some(1));
    if early {
        let first = disarm(&mut worker);
        assert(first.is_none());
    }
    let (poll, unused) = arm(&mut worker, 2);
    assert(poll == !early);
    if peer_finishes {
        let full = release_live(&mut dst, Some(cap));
        assert(full == (destination + 1 == cap));
    }
    if late || abandoned {
        let due = disarm(&mut worker);
        assert(due == (if early {None} else {Some(2u8)}));
        let repeated = disarm(&mut worker);
        assert(repeated.is_none());
    }
    if abandoned {
        let old = withdraw(&mut reply);
        assert(old == Slot::<Option<T>,u8>::Waiting(Some(1u8)));
    }
    let value = if poll {Some(value)} else {None};
    let rescan = release_live(&mut dst, Some(cap));
    assert(rescan == (!peer_finishes && destination + 1 == cap));
    let _ = disarm(&mut worker);
    let delivered = finish(&mut reply, value);
    let stale = disarm(&mut worker);
    assert(stale.is_none());
    if abandoned {
        assert(reply == Slot::<Option<T>,u8>::Taken);
        (src, dst, None, delivered.unwrap_err())
    } else {
        assert(delivered == Ok(Some(1u8)));
        let (taken, _) = observe(&mut reply, None);
        assert(reply == Slot::<Option<T>,u8>::Taken);
        match taken {
            Slot::Finished(v) => (src,dst,v,None),
            _ => {assert(false); (src,dst,None,None)}
        }
    }
}
}
