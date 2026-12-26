include!("wait_queue.rs");
include!("../src/primitives/listener_steps.rs");
use vstd::simple_pptr::PPtr;

macro_rules! checked_listener {
    (fn listening($id:ident:u128)->bool $active:block
     fn poll_listener<W>($q:ident:&mut BTreeMap<u128,W>, $t:ident:&mut u128, $n:ident:W)->Result<W,W> $update:block) => {
        verus! {
            fn listening($id:u128)->(out:bool)
                ensures out == ($id < u128::MAX),
            $active
            fn poll_listener<W>($q:&mut BTreeMap<u128,W>, $t:&mut u128, $n:W)->(out:Result<W,W>)
                requires btree_map_wf(old($q)), *old($t)<u128::MAX,
                ensures btree_map_wf(final($q)),
                    final($q)@.dom() == old($q)@.dom(),
                    if old($q)@.contains_key(*old($t)) {
                        *final($t)==*old($t) && out==Ok::<W,W>(old($q)@[*old($t)])
                        && final($q)@==old($q)@.insert(*old($t),$n)
                    } else {
                        *final($t)==u128::MAX && out==Err::<W,W>($n)
                        && final($q)@==old($q)@
                    },
            $update
        }
    };
}
listener_steps!(checked_listener);

verus! {
// No valid registration can require withdrawal of the ready sentinel.
// An earlier batch cannot alias a new listener registered after detach.
fn cancel<W>(q:&mut BTreeMap<u128,W>, ticket:u128, next:u128)
    -> (out:Option<W>)
    requires btree_map_wf(old(q)), fresh(old(q)@,next),
    ensures btree_map_wf(final(q)), final(q)@ == old(q)@.remove(ticket),
        out == (if old(q)@.contains_key(ticket) { Some(old(q)@[ticket]) } else { None }),
{
    if listening(ticket) {
        withdraw(q,ticket)
    } else {
        assert(!q@.contains_key(ticket));
        assert(q@ =~= q@.remove(ticket));
        None
    }
}

// Linear permissions witness reclaim of all three observers. Replacing
// the first observer, dying before detach, dying after detach, and
// observing selection before drop are all exercised on the real map.
fn lifetime<T>(a:T, b:T, c:T, cancel_pending:bool, cancel_selected:bool)
    -> (out:(T,T,T))
    ensures out == (a,b,c),
{
    let (p, Tracked(first)) = PPtr::new(a);
    let (r, Tracked(second)) = PPtr::new(b);
    let (s, Tracked(last)) = PPtr::new(c);
    let mut pending = BTreeMap::<u128,Option<PPtr<T>>>::new();
    let mut next = 0u128;
    assert(fresh(pending@,next));
    let mut id = book(&mut pending,&mut next,None);
    let initial = poll_listener(&mut pending,&mut id,Some(p));
    assert(initial == Ok::<_,Option<PPtr<T>>>(None));
    let old = match poll_listener(&mut pending,&mut id,Some(r)) {
        Ok(old) => old.unwrap(), Err(_) => { assert(false); p }
    };
    let a = old.into_inner(Tracked(first));
    let (live, unused) = if cancel_pending {
        assert(fresh(pending@,next));
        (cancel(&mut pending,id,next).unwrap().unwrap(), s)
    } else {
        let mut batch = detach(&mut pending);
        let other = book(&mut pending,&mut next,None);
        let unused = if cancel_selected {
            s
        } else {
            let unused = match poll_listener(&mut pending,&mut id,Some(s)) {
                Err(unused) => unused.unwrap(), Ok(_) => { assert(false); s }
            };
            let active = listening(id);
            assert(!active);
            unused
        };
        let removed = cancel(&mut pending,id,next);
        assert(removed.is_none() && pending@.contains_key(other));
        let listener = cancel(&mut pending,other,next);
        assert(listener == Some(None::<PPtr<T>>));
        let (_,live) = extract(&mut batch).unwrap();
        assert(batch@ =~= Map::<u128,Option<PPtr<T>>>::empty());
        (live.unwrap(),unused)
    };
    assert(pending@ =~= Map::<u128,Option<PPtr<T>>>::empty());
    (a,live.into_inner(Tracked(second)),unused.into_inner(Tracked(last)))
}
}

include!("../src/primitives/failure_steps.rs");
macro_rules! checked_fault {
    (fn retain_failure<F>($s:ident:&mut Option<F>,$f:ident:F,$u:ident:bool)->Option<F> $body:block) => {
        verus! {
            fn retain_failure<F>($s:&mut Option<F>,$f:F,$u:bool)->(out:Option<F>)
                ensures if $u || old($s).is_some() {
                    *final($s)==*old($s) && out==Some($f)
                } else {
                    *final($s)==Some($f) && out.is_none()
                },
            $body
        }
    }
}
failure_steps!(checked_fault);

verus! {
fn callback_failures<T>(first:T,second:T,unwinding:bool)->(out:(T,T))
    ensures out==(first,second),
{
    let (a,Tracked(one))=PPtr::new(first);
    let (b,Tracked(two))=PPtr::new(second);
    let mut saved=None;
    let immediate=retain_failure(&mut saved,a,unwinding);
    let discard=retain_failure(&mut saved,b,unwinding).unwrap();
    let recovered=if unwinding {immediate.unwrap()} else {saved.unwrap()};
    (recovered.into_inner(Tracked(one)),discard.into_inner(Tracked(two)))
}
}
