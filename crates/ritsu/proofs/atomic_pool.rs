// A complete successful steal from one lane. Includes the queue CAS,
// source and destination masks, exclusive slot handoff and reply.
mod cell { include!("../../verus-memory/proofs/exclusive_slot.rs"); }
use cell::AtomicSlot;
mod sleep { include!("idle.rs"); }
mod sweep { include!("victim.rs"); }
mod control { include!("control.rs"); }
mod worker {
    include!("inline.rs");
}
include!("../../verus-memory/proofs/index_lifetime.rs");
include!("../src/runtime/handoff_steps.rs");
macro_rules! checked_handoff {
    (fn accept_claim<T>($job:ident: Option<T>, $closed:ident: bool) -> Result<Option<T>, Option<T>> $accept:block
     fn stage_legacy<T>($a:ident:&mut Option<T>, $x:ident:T) $legacy_put:block
     fn take_legacy<T>($b:ident:&mut Option<T>) -> T $legacy_take:block
     fn stage_slot<T>($s:ident:&AtomicSlot<T>, $v:ident:T) $put:block
     fn take_slot<T>($t:ident:&AtomicSlot<T>) -> T $take:block) => {
        verus! {
            fn accept_claim<T>($job:Option<T>,$closed:bool) -> (out:Result<Option<T>,Option<T>>)
                ensures out == (if $closed {Err($job)} else {Ok($job)}),
            $accept
            fn stage_legacy<T>($a:&mut Option<T>, $x:T)
                requires old($a).is_none(),
                ensures *final($a) == Some($x),
            $legacy_put
            fn take_legacy<T>($b:&mut Option<T>) -> (out:T)
                requires old($b).is_some(),
                ensures *old($b)==Some(out),final($b).is_none(),
            $legacy_take
            fn stage_slot<T>($s:&mut AtomicSlot<T>, $v:T)
                requires old($s).wf(),old($s).value().is_none(),
                ensures final($s).wf(),final($s).value() == Some($v),
            $put
            fn take_slot<T>($t:&mut AtomicSlot<T>) -> (out:T)
                requires old($t).wf(), old($t).value().is_some(),
                ensures final($t).wf(),old($t).value() == Some(out), final($t).value().is_none(),
            $take
        }
    }
}
handoff_steps!(checked_handoff);
verus! {
fn stolen_task<T>(name:u64, value:T, destination:u8, polls:usize, cancelled:bool, abandoned:bool, debt:bool, closed_worker:bool, clean:bool,
    lane:usize, byte:u8, shards:usize, cursor:usize, external:usize, compact:usize, upgrade:bool,
    atomic:bool, phase:u8, competing:bool, peer:bool, turns:u8, priority:bool, prior:bool, embedded:bool, escaped:usize)
    -> (out:(u8,u8,Option<T>,Option<T>))
    requires escaped<=usize::MAX-5, (!embedded || closed_worker || (cancelled && polls==0)) ==> escaped==0,
        phase<5, turns<32, 0 < destination < 128, external<usize::MAX, compact<usize::MAX,
        lane<shards, cursor<shards, byte<7, lane as int*7+byte<=usize::MAX,
    ensures
        out.0 == 127, out.1 == destination,
        out.2 == (if closed_worker || cancelled || abandoned || !clean {None} else {Some(value)}),
        out.3 == (if !closed_worker && !cancelled && (abandoned || !clean) {Some(value)} else {None}),
{
    let empty = [0u8;8];
    let ghost initial = Map::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8], |i:u8|Phase::Free);
    proof {
        partition_initial();
        assert(plain(empty) =~= empty);
        assert(live_word(127,empty,initial));
    }
    let (source,Tracked(mut free))=PAtomicU8::new(127);
    let granted=reserve_attempt(&source,Tracked(&mut free),127,Ghost(empty),Ghost(initial));
    let id=granted.unwrap().unwrap();
    let ghost reserved = initial.insert(id,Phase::Reserved);
    let mut slot = AtomicSlot::new();
    let control=control::Control::allocate(name,external);
    let mut legacy=None;
    if atomic {
        stage_slot(&mut slot, (control,value));
    } else {
        stage_legacy(&mut legacy, (control,value));
    }
    proof {pointer_cut(free.value(),plain(empty),reserved,id,Phase::Initialized);}
    let ghost staged = reserved.insert(id,Phase::Initialized);
    let (queue,Tracked(mut tickets))=PAtomicU64::new(u64_from_le_bytes(&empty));
    // The thief has room through the relevant scan.
    // 0 scans before publication, 1 registers first but scans later,
    // 2 registers after publication, 3 registers after both signals,
    // 4 stays busy with local work even on the periodic scan.
    let (marker,Tracked(mut idle))=PAtomicU8::new(0);
    if phase<=1 {
        sleep::register_available(&marker,Tracked(&mut idle));
    }
    if phase==0 {
        let initial_scan=snapshot(queue.load(Tracked(&tickets)));
        proof { injective(initial_scan,empty); }
        let absent=victim(initial_scan);
        assert(absent.is_none());
    }
    let ghost previous=(free.value(),staged);
    let accepted=publish_attempt(&queue,Tracked(&mut tickets),empty,id,false,Ghost(previous),
        Ghost(empty),Ghost(free.value()),Ghost(staged)).unwrap();
    assert(accepted);
    if phase==2 {
        sleep::register_available(&marker,Tracked(&mut idle));
    }
    let (won,other)=sleep::compete(&marker,Tracked(&mut idle),competing,peer);
    if phase==3 {
        sleep::register_available(&marker,Tracked(&mut idle));
    }
    let ghost published=staged.insert(id,Phase::Published);
    let delay=if phase==4 {
        assert(!won && !other && idle.value()==0);
        sleep::until_peer(turns,true,false)
    } else {
        sleep::until_scan(turns,phase!=0)
    };
    assert(delay<=33 && (phase==4 || delay<=31));
    let word=snapshot(queue.load(Tracked(&tickets)));
    proof {
        let x=choose|x:[u8;8]| #[trigger] encoded(x)==tickets.value()
            && live_word(free.value(),x,published) && !closed(x) && !blocked(x)
            && contents(x)==contents(empty).push(id) && len(x)==len(empty)+1;
        injective(x,word);
        assert(len(word)==1 && !blocked(word));
    }

    let found=victim(word);
    assert(found.is_some());
    assert((phase!=0 && found.is_some()) || won || other);
    let (target,Tracked(mut available))=PAtomicU8::new(destination);
    let (index,remaining)=reserve_mask(destination).unwrap();
    proof {selection(destination);}
    let grant=target.compare_exchange(Tracked(&mut available),destination,remaining);
    assert(grant.is_ok());
    let result=if priority {
        oldest_attempt(&queue,Tracked(&mut tickets),word,Ghost(word),Ghost(free.value()),Ghost(published))
    } else {
        claim_attempt(&queue,Tracked(&mut tickets),word,true,Ghost(word),Ghost(free.value()),Ghost(published))
    };
    let taken=result.unwrap().unwrap();
    assert(taken==id);
    let ghost claimed=published.insert(id,Phase::Claimed);
    let ghost after=choose |after:[u8;8]| #[trigger] encoded(after)==tickets.value()
        && live_word(free.value(),after,claimed) && len(after)+1==len(word);
    let task=if atomic {take_slot(&mut slot)}else{take_legacy(&mut legacy)};
    proof {pointer_cut(free.value(),plain(after),claimed,taken,Phase::Returned);}
    let ghost returned=claimed.insert(taken,Phase::Returned);
    release_slot(&source,Tracked(&mut free),taken,Ghost(after),Ghost(returned));
    proof {
        let ghost restored=returned.insert(taken,Phase::Free);
        assert forall |i:u8| i < 7 implies #[trigger] free_bit(free.value(),i) by {
            assert(restored[i]==Phase::Free);
        }
        let ghost b=free.value();
        all_returned(b);
    }
    let (control,payload)=task;
    let identity=control.identity(Ghost(name),external);
    let (retired,observed,discarded)=match accept_claim(Some((identity,payload)),closed_worker) {
        Ok(job) => {
            let (identity,payload)=job.unwrap();
            worker::settle_after_pending(identity,polls,payload,cancelled,abandoned,debt,clean,prior,lane,byte,shards,cursor,
                &target,Tracked(&mut available),index)
        }
        Err(rejected) => {
            let (identity,payload)=rejected.unwrap();
            worker::discard_unstarted(identity,payload,false,&target,Tracked(&mut available),index)
        }
    };
    let reclaimed=control::retire_observer(control,retired,external,compact,upgrade,embedded && !closed_worker && (polls>0 || !cancelled),escaped);
    assert(reclaimed==name);
    (source.load(Tracked(&free)),target.load(Tracked(&available)),observed,discarded)
}

proof fn all_returned(b:u8)
    requires b<128, forall|i:u8| i<7 ==> #[trigger] free_bit(b,i),
    ensures b==127,
{
        assert(free_bit(b,0) && free_bit(b,1) && free_bit(b,2) && free_bit(b,3));
        assert(free_bit(b,4) && free_bit(b,5) && free_bit(b,6));
        assert(b==127u8) by(bit_vector)
            requires b < 128u8, b & (1u8 << 0u8) != 0u8, b & (1u8 << 1u8) != 0u8, b & (1u8 << 2u8) != 0u8,
                     b & (1u8 << 3u8) != 0u8, b & (1u8 << 4u8) != 0u8, b & (1u8 << 5u8) != 0u8, b & (1u8 << 6u8) != 0u8;
}

// A successful close linearizes either before publication or in the
// interval after enqueue and before a claim. Exercise a stale CAS in
// each direction, then retry against the observed word.
fn close_overlap<T>(name:u64,value:T,atomic:bool,local:bool,early:bool,
                    direct:usize,compact:usize,upgrade:bool)
    -> (out:(bool,u8,u64))
    requires direct<usize::MAX,compact<usize::MAX,
    ensures out==(!early,127u8,name),
{
    let empty=[0u8;8];
    let ghost initial=Map::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8], |i:u8|Phase::Free);
    proof { partition_initial(); assert(plain(empty) =~= empty); }
    let (mask,Tracked(mut free))=PAtomicU8::new(127);
    let id=reserve_attempt(&mask,Tracked(&mut free),127,Ghost(empty),Ghost(initial)).unwrap().unwrap();
    let bits=mask.load(Tracked(&free));
    let ghost reserved=initial.insert(id,Phase::Reserved);
    let mut slot=AtomicSlot::new();
    let control=control::Control::allocate(name,direct);
    let mut legacy=None;
    if atomic { stage_slot(&mut slot,(control,value)); }
    else { stage_legacy(&mut legacy,(control,value)); }
    proof { pointer_cut(bits,plain(empty),reserved,id,Phase::Initialized); }
    let ghost staged=reserved.insert(id,Phase::Initialized);
    let ghost state=(bits,staged);
    let ghost published=staged.insert(id,Phase::Published);
    let ghost returned=staged.insert(id,Phase::Returned);
    let (queue,Tracked(mut tickets))=PAtomicU64::new(u64_from_le_bytes(&empty));
    if early {
        let closed=close_attempt(&queue,Tracked(&mut tickets),empty,Ghost(state),Ghost(empty),Ghost(bits),Ghost(staged));
        assert(closed==Ok::<bool,u64>(true));
    }
    let actual=snapshot(queue.load(Tracked(&tickets)));
    proof {
        if early {
            let x=choose|x:[u8;8]| #[trigger] encoded(x)==tickets.value()
                && live_word(bits,x,staged) && closed(x) && ids(x)==ids(empty);
            injective(x,actual);
            projection(actual);
        } else { injective(empty,actual); }
        assert(len(actual)==0 && closed(actual)==early);
    }
    if early {
        let stale=publish_attempt(&queue,Tracked(&mut tickets),empty,id,local,Ghost(state),Ghost(actual),Ghost(bits),Ghost(staged));
        assert(stale.is_err());
    }
    let sent=publish_attempt(&queue,Tracked(&mut tickets),actual,id,local,Ghost(state),Ghost(actual),Ghost(bits),Ghost(staged)).unwrap();
    assert(sent==!early);
    if sent {
        let before=snapshot(queue.load(Tracked(&tickets)));
        proof {
            let x=choose|x:[u8;8]| #[trigger] encoded(x)==tickets.value()
                && live_word(bits,x,published) && !closed(x) && len(x)==1;
            injective(x,before);
        }
        let stale=close_attempt(&queue,Tracked(&mut tickets),empty,Ghost(state),Ghost(before),Ghost(bits),Ghost(published));
        assert(stale.is_err());
        let success=close_attempt(&queue,Tracked(&mut tickets),before,Ghost((bits,published)),Ghost(before),Ghost(bits),Ghost(published));
        assert(success==Ok::<bool,u64>(true));
        let sealed=snapshot(queue.load(Tracked(&tickets)));
        proof {
            let x=choose|x:[u8;8]| #[trigger] encoded(x)==tickets.value()
                && live_word(bits,x,published) && closed(x) && ids(x)==ids(before);
            injective(x,sealed);
            projection(before);
            projection(sealed);
            assert(len(sealed)==1);
        }
        let lost=claim_attempt(&queue,Tracked(&mut tickets),sealed,true,Ghost(sealed),Ghost(bits),Ghost(published)).unwrap();
        assert(lost.is_none());
        let owner=claim_attempt(&queue,Tracked(&mut tickets),sealed,false,Ghost(sealed),Ghost(bits),Ghost(published)).unwrap();
        assert(owner==Some(id));
    }
    let end=snapshot(queue.load(Tracked(&tickets)));
    let (control,payload)=if atomic { take_slot(&mut slot) } else { take_legacy(&mut legacy) };
    proof {
        if sent {
            let claimed=published.insert(id,Phase::Claimed);
            let x=choose|x:[u8;8]| #[trigger] encoded(x)==tickets.value()
                && live_word(bits,x,claimed) && closed(x) && len(x)==0;
            injective(x,end);
            pointer_cut(bits,plain(end),claimed,id,Phase::Returned);
            assert(claimed.insert(id,Phase::Returned) =~= returned);
        } else { injective(actual,end); }
        assert(len(end)==0 && closed(end));
    }
    let drained=claim_attempt(&queue,Tracked(&mut tickets),end,false,Ghost(end),Ghost(bits),Ghost(returned)).unwrap();
    assert(drained.is_none());
    let identity=control.identity(Ghost(name),direct);
    let (retired,_,_)=worker::discard_unstarted(identity,payload,!sent,&mask,Tracked(&mut free),id);
    let expected=return_cut(bits,id,Ghost(plain(end)),Ghost(returned));
    proof {
        assert(expected==free.value());
        assert(returned.insert(id,Phase::Free) =~= initial);
        assert forall|i:u8| i<7 implies #[trigger] free_bit(expected,i) by {
            assert(initial[i]==Phase::Free);
        }
        all_returned(expected);
    }
    let reclaimed=control::retire_observer(control,retired,direct,compact,upgrade,false,0);
    (sent,mask.load(Tracked(&free)),reclaimed)
}

// A still-published movable ticket cannot gain predecessors when some
// other ticket is appended or claimed. Track the occurrence by position,
// rather than interpreting reuse of the same byte as continuity.
proof fn survivor(q:Seq<u8>,at:int,selected:int,newcomer:u8)
    requires 0<=at<q.len(), 0<=selected<q.len(),at!=selected,
    ensures q.push(newcomer)[at]==q[at],
        q.remove(selected)[if selected<at {at-1} else {at}]==q[at],
        0<=(if selected<at {at-1} else {at})<=at,
{
    q.remove_ensures(selected);
}

// At a successful priority claim the tracked occurrence is either
// selected now or moves strictly closer to the front, even if pinned
// jobs precede it. Arbitrary ordinary removals and arrivals in between
// preserve this decrease by survivor.
proof fn priority_progress(q:[u8;8],after:[u8;8],id:u8,at:int)
    requires valid(q),valid(after),matched_oldest(q,after,id),
        0<=at<len(q),q[at]<128,
    ensures at<7,
        id==q[at] || (0<=at-1<len(after) && contents(after)[at-1]==q[at]),
{
    let i=choose|i:usize| #[trigger] oldest_chosen(q,i)
        && q[i as int]==id && contents(after)==contents(q).remove(i as int);
    if at<i { assert(q[at]>=128); }
    assert(contents(q)[at]==q[at]);
    if i<at {
        contents(q).remove_ensures(i as int);
        assert(contents(after).len()==len(after));
    }
}

fn priority_service(cell:&PAtomicU64,Tracked(perm):Tracked<&mut PermissionU64>,seen:[u8;8],
    Ghost(bits):Ghost<u8>,Ghost(slots):Ghost<Map<u8,Phase>>,Ghost(at):Ghost<int>,
    peer:usize,lane:usize,workers:usize,lanes:usize)->(out:u8)
    requires peer<workers,lane<lanes,live_word(bits,seen,slots),
        old(perm).id()==cell.id(),old(perm).value()==encoded(seen),
        !closed(seen),0<=at<len(seen),seen[at]<128,
    ensures final(perm).id()==cell.id(),
        exists|after:[u8;8]| #[trigger] encoded(after)==final(perm).value()
            && live_word(bits,after,slots.insert(out,Phase::Claimed))
            && (out==seen[at] || (0<=at-1<len(after) && contents(after)[at-1]==seen[at])),
{
    assert(!blocked(seen));
    let id=oldest_attempt(cell,Tracked(perm),seen,Ghost(seen),Ghost(bits),Ghost(slots)).unwrap().unwrap();
    proof {
        let after=choose|after:[u8;8]| #[trigger] encoded(after)==perm.value()
            && live_word(bits,after,slots.insert(id,Phase::Claimed))
            && matched_oldest(seen,after,id) && len(after)+1==len(seen);
        priority_progress(seen,after,id,at);
    }
    sweep::priority_visit(peer,lane,workers,lanes,Ghost(at),Ghost(id==seen[at]));
    id
}
}
