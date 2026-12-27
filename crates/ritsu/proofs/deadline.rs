// The production timer holds its B-tree lock across the monotonic clock
// recheck and update. Ordered key comparisons and the clock are trusted.
use vstd::prelude::*;
use vstd::std_specs::btree::*;
type K = (u64,u64);
use std::collections::BTreeMap;
use vstd::std_specs::iter::IteratorSpec;
use vstd::laws_cmp::obeys_cmp;
include!("../src/io/deadline_steps.rs");
macro_rules! checked_deadline {
    (fn advance_sleep<D:Ord+Copy>($s:ident:&mut Option<D>,$d:ident:D)->bool $hint:block
     fn elapsed<D:Ord>($due:ident:D,$now:ident:D)->bool $time:block
     fn deadline_head<K:Ord+Copy,W>($m:ident:&BTreeMap<K,W>)->Option<K> {
        let $keys:ident=$map:ident.keys();
        $($selection:tt)*
     }
     fn remove_timer<K:Ord,W>($q:ident:&mut BTreeMap<K,W>,$k:ident:K)->Option<W> $remove:block
     fn check_clock<D:Ord+Copy,W>($c:ident:&mut BTreeMap<(D,u64),W>,$time_at:ident:D)->(Option<D>,Option<W>) $clock:block
     fn update_timer<K:Ord,W>($r:ident:&mut BTreeMap<K,W>,$j:ident:K,$v:ident:W,$e:ident:bool)->(Option<W>,Option<W>) $update:block) => {
        verus! {
            fn advance_sleep($s:&mut Option<u64>,$d:u64)->(out:bool)
                ensures out==(old($s).is_none() || old($s).unwrap()>$d),
                    *final($s)==if out {Some($d)}else{*old($s)},
                    final($s).is_some() && final($s).unwrap()<=$d,
            $hint
            fn elapsed($due:u64,$now:u64)->(out:bool)
                ensures out==($due<=$now),
            $time
            fn deadline_head<W>($m:&BTreeMap<K,W>) -> (out:Option<K>)
                requires btree_map_wf($m),
                ensures match out {
                    Some(k) => $m@.contains_key(k) && forall|j:K| #[trigger] $m@.contains_key(j) ==> earlier(k,j),
                    None => $m@ == Map::<K,W>::empty(),
                },
            {
                let $keys = $map.keys();
                let ghost ks = $keys.remaining();
                proof {
                    assert(key_obeys_cmp_spec::<K>());
                    assert(ks.unref().to_set() == $m@.dom());
                    assert(increasing_seq(ks));
                    assert(obeys_cmp::<K>());
                    if ks.len() > 0 {
                        assert(ks.unref().to_set().contains(ks.unref()[0]));
                        assert forall|j:K| #[trigger] $m@.contains_key(j) implies earlier(*ks[0],j) by {
                            assert(ks.unref().contains(j));
                            let i = choose|i:int| 0<=i<ks.unref().len() && ks.unref()[i] == j;
                            assert(*ks[i] == j);
                            if i>0 {
                                assert(<&K as vstd::std_specs::cmp::OrdSpec>::cmp_spec(&ks[0], &ks[i]) is Less);
                                assert(<K as vstd::std_specs::cmp::OrdSpec>::cmp_spec(ks[0],ks[i]) is Less);
                            }
                        }
                    } else {
                        assert(ks.unref() =~= Seq::<K>::empty());
                        assert($m@ =~= Map::<K,W>::empty());
                    }
                }
                $($selection)*
            }

            fn remove_timer<W>($q:&mut BTreeMap<K,W>,$k:K)->(out:Option<W>)
                requires btree_map_wf(old($q)),
                ensures btree_map_wf(final($q)),final($q)@==old($q)@.remove($k),
                    out==if old($q)@.contains_key($k){Some(old($q)@[$k])}else{None},
            $remove
            fn check_clock<W>($c:&mut BTreeMap<K,W>,$time_at:u64)->(out:(Option<u64>,Option<W>))
                requires btree_map_wf(old($c)),
                ensures btree_map_wf(final($c)),
                    match out.1 {
                        Some(w) => out.0.is_none() && exists|k:K|
                            #[trigger] old($c)@.contains_key(k) && old($c)@[k]==w
                            && final($c)@==old($c)@.remove(k) && k.0<=$time_at
                            && (forall|z:K| #[trigger] old($c)@.contains_key(z) ==> earlier(k,z)),
                        None => final($c)@==old($c)@ && match out.0 {
                            None=>old($c)@.dom().is_empty(),
                            Some(at)=>at>$time_at && forall|z:K| #[trigger] old($c)@.contains_key(z) ==> at<=z.0,
                        }
                    },
            $clock
            fn update_timer<W>($r:&mut BTreeMap<K,W>,$j:K,$v:W,$e:bool)->(out:(Option<W>,Option<W>))
                requires btree_map_wf(old($r)),
                ensures btree_map_wf(final($r)),
                    final($r)@==if $e {old($r)@.remove($j)} else {old($r)@.insert($j,$v)},
                    out.0==if old($r)@.contains_key($j) {Some(old($r)@[$j])} else {None},
                    out.1==if $e {Some($v)} else {None},
            $update
        }
    }
}
verus! {
spec fn earlier(x:K,y:K)->bool { x.0<y.0 || (x.0==y.0 && x.1<=y.1) }
}
deadline_steps!(checked_deadline);
fn main(){}

verus! {
spec fn due_set<W>(q:Map<K,W>,deadline:u64)->Set<K> {
    q.dom().filter(|k:K| k.0<=deadline)
}

// A pending timer cannot join the expired prefix after the target
// deadline. A delayed poll that elapsed during a waker clone unregisters
// its old observer and completes without inserting a stale key.
fn admission<W>(q:&mut BTreeMap<K,W>,key:K,next:W,now:u64,target:K)
    requires btree_map_wf(old(q)),target.0<=now,key!=target,old(q)@.contains_key(target),
    ensures btree_map_wf(final(q)),final(q)@.contains_key(target),
        final(q)@[target]==old(q)@[target],
        due_set(final(q)@,target.0).subset_of(due_set(old(q)@,target.0)),
{
    let expired=elapsed(key.0,now);
    let (_displaced,unused)=update_timer(q,key,next,expired);
    assert(unused.is_some()==expired);
    assert forall |k:K| #[trigger] due_set(q@,target.0).contains(k)
        implies due_set(old(q)@,target.0).contains(k) by {
        if !expired {assert(k!=key);}
    }
}

// A driver turn returns exactly one due observer. Every turn removes
// one key from the finite due set even when deadlines tie.
fn fire<W>(q:&mut BTreeMap<K,W>,now:u64,target:K)->(out:(bool,W))
    requires btree_map_wf(old(q)),target.0<=now,old(q)@.contains_key(target),
    ensures btree_map_wf(final(q)),
        due_set(final(q)@,target.0).len()<due_set(old(q)@,target.0).len(),
        if out.0 { out.1==old(q)@[target] } else { final(q)@.contains_key(target) && final(q)@[target]==old(q)@[target] },
{
    let ghost before=q@;
    let (wait,result)=check_clock(q,now);
    if result.is_none() {
        if wait.is_none() { assert(before.dom().is_empty()); }
        assert(false);
    }
    let wake=result.unwrap();
    let ghost chosen=choose|k:K| #[trigger] before.contains_key(k) && before[k]==wake
        && q@==before.remove(k) && k.0<=now
        && (forall|z:K| #[trigger] before.contains_key(z) ==> earlier(k,z));
    assert(earlier(chosen,target));
    assert(due_set(before,target.0).contains(chosen));
    assert(due_set(q@,target.0) =~= due_set(before,target.0).remove(chosen));
    let fired=!q.contains_key(&target);
    (fired,wake)
}

// Conditional liveness. Time reaches target, driver turns continue,
// and no caller cancels or repolls target. Between turns any one
// competing registration may refresh, cancel or enter the queue.
fn service(initial:BTreeMap<K,u64>,target:K,now:u64,later:Vec<K>)->(out:u64)
    requires btree_map_wf(&initial),initial@.contains_key(target),target.0<=now,
    ensures out==initial@[target],
{
    let mut q=initial;
    let mut i=0usize;
    loop
        invariant btree_map_wf(&q), q@.contains_key(target),
            initial@.contains_key(target), q@[target]==initial@[target],
            target.0<=now, i<=later.len(),
        decreases due_set(q@,target.0).len(),
    {
        let ghost before=due_set(q@,target.0);
        let (key,observer)=fire(&mut q,now,target);
        if key {return observer;}
        let ghost suffix=due_set(q@,target.0);
        assert(suffix.len()<before.len());
        if i<later.len() {
            let other=later[i];
            if other!=target {
                admission(&mut q,other,0,now,target);
                proof {vstd::set_lib::lemma_len_subset(due_set(q@,target.0),suffix);}
            }
            i+=1;
        }
    }
}
}

verus! {
// The advertised sleep time can become stale after a cancellation. It is
// still a lower bound on every remaining timer, so the driver can only
// recheck early. Only a strictly earlier insertion requires notification.
spec fn advertised<W>(q:Map<K,W>,wait:Option<u64>)->bool {
    forall|k:K| #[trigger] q.contains_key(k) ==> wait.is_some() && wait.unwrap()<=k.0
}
fn register_hint<W>(q:&mut BTreeMap<K,W>,waiting:&mut Option<u64>,key:K,next:W)->(out:bool)
    requires btree_map_wf(old(q)),advertised(old(q)@,*old(waiting)),
    ensures btree_map_wf(final(q)),advertised(final(q)@,*final(waiting)),
        final(q)@==old(q)@.insert(key,next),
        out==(old(waiting).is_none() || key.0<old(waiting).unwrap()),
{
    let (_,unused)=update_timer(q,key,next,false);
    assert(unused.is_none());
    let notify=advance_sleep(waiting,key.0);
    assert forall|k:K| #[trigger] q@.contains_key(k) implies
        waiting.is_some() && waiting.unwrap()<=k.0 by {
        if k!=key {assert(old(q)@.contains_key(k));}
    }
    notify
}
fn cancel_hint<W>(q:&mut BTreeMap<K,W>,waiting:Option<u64>,key:K)
    requires btree_map_wf(old(q)),advertised(old(q)@,waiting),
    ensures btree_map_wf(final(q)),advertised(final(q)@,waiting),
{
    let _=remove_timer(q,key);
}
fn sleep_until<W>(q:&mut BTreeMap<K,W>,now:u64)->(out:(Option<u64>,Option<W>))
    requires btree_map_wf(old(q)),
    ensures btree_map_wf(final(q)),
        out.1.is_none() ==> advertised(final(q)@,out.0),
{
    check_clock(q,now)
}
}

include!("../src/io/race_steps.rs");
macro_rules! checked_race {
    (fn resolve<T,E>($v:ident:Option<T>,$e:ident:bool,$err:ident:E)->Option<Result<T,E>> $body:block) => {
        verus! {
            fn resolve<T,E>($v:Option<T>,$e:bool,$err:E)->(out:Option<Result<T,E>>)
                ensures out.is_some()==($v.is_some() || $e),
                    $v.is_some() ==> out==Some(Ok::<T,E>($v.unwrap())),
                    $v.is_none() && $e ==> out==Some(Err::<T,E>($err)),
            $body
        }
    };
}
race_steps!(checked_race);

verus! {

// Simulation uses a monotonically increasing serial shared across all
// deadlines. A late registration sends immediately and displaces nothing.
spec fn fresh_serial<W>(m:Map<K,W>,serial:u64)->bool {
    forall|k:K| #[trigger] m.contains_key(k) ==> k.1<serial
}

fn sim_register<W>(q:&mut BTreeMap<K,W>,key:K,next:W,now:u64)->(ready:Option<W>)
    requires btree_map_wf(old(q)),fresh_serial(old(q)@,key.1),key.1<u64::MAX,
    ensures btree_map_wf(final(q)),fresh_serial(final(q)@,(key.1+1) as u64),
        if key.0<=now {
            ready==Some(next) && final(q)@==old(q)@
        } else {
            ready.is_none() && final(q)@==old(q)@.insert(key,next)
        },
{
    assert(!old(q)@.contains_key(key));
    let due=elapsed(key.0,now);
    let (displaced,ready)=update_timer(q,key,next,due);
    assert(displaced.is_none());
    if due { assert(q@ =~= old(q)@); }
    assert forall|k:K| #[trigger] q@.contains_key(k) implies k.1<key.1+1 by {
        if k!=key {assert(old(q)@.contains_key(k));}
    }
    ready
}

// A tied peer with another serial survives cancellation. Once the
// expiration batch owns this sender, a later removal returns nothing.
fn sim_cancel<W>(q:&mut BTreeMap<K,W>,key:K,peer:K,serial:u64)->(out:Option<W>)
    requires btree_map_wf(old(q)),fresh_serial(old(q)@,serial),key!=peer,
    ensures btree_map_wf(final(q)),fresh_serial(final(q)@,serial),
        !final(q)@.contains_key(key),
        out==if old(q)@.contains_key(key){Some(old(q)@[key])}else{None},
        old(q)@.contains_key(peer) ==> final(q)@.contains_key(peer) && final(q)@[peer]==old(q)@[peer],
{
    let sender=remove_timer(q,key);
    assert forall|k:K| #[trigger] q@.contains_key(k) implies k.1<serial by {
        assert(old(q)@.contains_key(k));
    }
    sender
}
}
