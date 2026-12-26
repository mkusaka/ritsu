// A complete successful steal from one lane. Includes the queue CAS,
// source and destination masks, exclusive slot handoff and reply.
mod cell { include!("../../verus-memory/proofs/exclusive_slot.rs"); }
use cell::AtomicSlot;
mod sleep { include!("idle.rs"); }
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
    atomic:bool, phase:u8, competing:bool, peer:bool, turns:u8)
    -> (out:(u8,u8,Option<T>,Option<T>))
    requires phase<4, turns<32, 0 < destination < 128, external<usize::MAX, compact<usize::MAX,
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
    // The thief has room, no local job and reaches its last scan.
    // 0 scans before publication, 1 registers first but scans later,
    // 2 registers after publication, 3 registers after both signals.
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
    let delay=sleep::until_scan(turns,phase!=0);
    assert(delay<=31);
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
    let result=claim_attempt(&queue,Tracked(&mut tickets),word,true,Ghost(word),Ghost(free.value()),Ghost(published));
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
        assert(free_bit(b,0) && free_bit(b,1) && free_bit(b,2) && free_bit(b,3));
        assert(free_bit(b,4) && free_bit(b,5) && free_bit(b,6));
        assert(b==127u8) by(bit_vector)
            requires b < 128u8, b & (1u8 << 0u8) != 0u8, b & (1u8 << 1u8) != 0u8, b & (1u8 << 2u8) != 0u8,
                     b & (1u8 << 3u8) != 0u8, b & (1u8 << 4u8) != 0u8, b & (1u8 << 5u8) != 0u8, b & (1u8 << 6u8) != 0u8;
    }
    let (control,payload)=task;
    let identity=control.identity(Ghost(name),external);
    let (retired,observed,discarded)=match accept_claim(Some((identity,payload)),closed_worker) {
        Ok(job) => {
            let (identity,payload)=job.unwrap();
            worker::settle_after_pending(identity,polls,payload,cancelled,abandoned,debt,clean,lane,byte,shards,cursor,
                &target,Tracked(&mut available),index)
        }
        Err(rejected) => {
            let (identity,payload)=rejected.unwrap();
            worker::discard_unstarted(identity,payload,&target,Tracked(&mut available),index)
        }
    };
    let reclaimed=control::retire_observer(control,retired,external,compact,upgrade);
    assert(reclaimed==name);
    (source.load(Tracked(&free)),target.load(Tracked(&available)),observed,discarded)
}
}
