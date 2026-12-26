// SC account of the worker registration and publisher's unpark decision.
// The store/load fences in the actual worker are tested separately by Loom.
use vstd::prelude::*;
use vstd::atomic::{PAtomicU8,PAtomicBool,PermissionU8};
include!("../src/runtime/idle_steps.rs");
macro_rules! checked_idle {
    ($a:item $b:item $c:item
     fn registration($f:ident:bool)->u8 $state:block
     fn interested($s:ident:u8,$t:ident:bool)->bool $wake:block
     fn refresh_capacity($o:ident:bool,$n:ident:bool)->bool $retry:block
     fn scan_peers($r:ident:bool,$i:ident:u8)->bool $scan:block
     fn prefer_peer($idle:ident:bool,$turn:ident:u8,$busy:ident:bool,$warm:ident:bool)->bool $priority:block
     fn scan_local($full:ident:bool,$draining:ident:bool,$hint:ident:bool)->bool $local:block
     fn next_turn($j:ident:u8)->u8 $next:block) => {
        verus! {
            $a $b $c
            fn registration($f:bool)->(out:u8)
                ensures out==(if $f {1u8} else {2u8}),
            $state
            fn interested($s:u8,$t:bool)->(out:bool)
                ensures out==(if $t {$s==1} else {$s!=0}),
            $wake
            fn refresh_capacity($o:bool,$n:bool)->(out:bool)
                ensures out==(!$o && $n),
            $retry
            fn scan_peers($r:bool,$i:u8)->(out:bool)
                ensures out==($r || $i==0),
            $scan
            fn prefer_peer($idle:bool,$turn:u8,$busy:bool,$warm:bool)->(out:bool)
                ensures out==(!$idle && $turn==1 && $busy && $warm),
            $priority
            fn scan_local($full:bool,$draining:bool,$hint:bool)->(out:bool)
                ensures out==($full || $draining || $hint),
            $local
            fn next_turn($j:u8)->(out:u8)
                requires $j<32,
                ensures out<32, out==(if $j==31 {0int} else {$j+1}),
            $next
        }
    }
}
idle_steps!(checked_idle);
verus! {
fn signal(marker:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,thief:bool)->(out:bool)
    requires old(perm).id()==marker.id(), old(perm).value()<=2,
    ensures final(perm).id()==marker.id(),
        out==(if thief {old(perm).value()==1} else {old(perm).value()!=0}),
        final(perm).value()==(if out {0u8} else {old(perm).value()}),
{
    let seen=marker.load(Tracked(perm));
    if !interested(seen,thief) {return false;}
    if thief {
        marker.compare_exchange(Tracked(perm),AVAILABLE,ACTIVE).is_ok()
    } else {
        marker.swap(Tracked(perm),ACTIVE)!=ACTIVE
    }
}

// Publishing precedes the signal check. Registration precedes the scan.
// Publication inside that interval may give both discovery and notification.
fn registration_race(early:bool, delayed_signal:bool, peer:bool, room:bool)->(out:(bool,bool))
    requires peer ==> room,
    ensures out.0 || out.1,
{
    let (marker,Tracked(mut idle))=PAtomicU8::new(ACTIVE);
    let (queue,Tracked(mut ready))=PAtomicBool::new(false);
    if early {queue.store(Tracked(&mut ready),true);}
    let notified=if early && !delayed_signal {
        signal(&marker,Tracked(&mut idle),peer)
    } else {false};
    marker.store(Tracked(&mut idle),registration(room));
    let found=queue.load(Tracked(&ready));
    if !early {queue.store(Tracked(&mut ready),true);}
    let notified=if !early || delayed_signal {
        signal(&marker,Tracked(&mut idle),peer)
    } else {notified};
    (found,notified)
}

fn last_credit(early:bool)->(retry:bool)
    ensures retry==early,
{
    let (seats,Tracked(mut count))=PAtomicU8::new(0);
    let before=seats.load(Tracked(&count))!=0;
    assert(0u8 | 1u8 == 1u8) by(bit_vector);
    if early {let _=seats.fetch_or(Tracked(&mut count),1);}
    let marker=registration(before);
    let after=!before && seats.load(Tracked(&count))!=0;
    let retry=refresh_capacity(before,after);
    let should_unpark=interested(marker,false);
    assert(retry || should_unpark);
    retry
}

// Conditional service bound for a physically available worker without
// local arrivals. A sleeping worker always scans before parking.
pub fn until_scan(initial:u8,armed:bool)->(out:u8)
    requires initial<32,
    ensures out<=31, armed ==> out==0,
{
    let mut turns=initial;
    let mut ticks=0u8;
    while !scan_peers(armed,turns)
        invariant turns<32, ticks<=31, armed ==> ticks==0,
            turns>0 ==> ticks<turns,
        decreases if turns==0 {0int} else {32-turns},
    {
        turns=next_turn(turns);
        ticks+=1;
    }
    ticks
}
}
fn main(){}

verus! {
pub fn register_available(marker:&PAtomicU8, Tracked(perm):Tracked<&mut PermissionU8>)
    requires old(perm).id()==marker.id(),
    ensures final(perm).id()==marker.id(),final(perm).value()==1,
{
    marker.store(Tracked(perm),registration(true));
}

// A thief's interest load can become stale if a second publisher takes
// the same unpark obligation. Neither publisher may return it twice.
pub fn compete(marker:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,other:bool,peer:bool)
    ->(out:(bool,bool))
    requires old(perm).id()==marker.id(), old(perm).value()<=1,
    ensures final(perm).id()==marker.id(),final(perm).value()==0,
        (out.0||out.1)==(old(perm).value()==1),!(out.0&&out.1),
{
    let seen=marker.load(Tracked(perm));
    let eligible=interested(seen,true);
    let competing=if other {signal(marker,Tracked(perm),peer)} else {false};
    let chosen=if eligible {
        marker.compare_exchange(Tracked(perm),AVAILABLE,ACTIVE).is_ok()
    } else {false};
    (chosen,competing)
}
}

verus! {
// The producer hint can be stale or lost without delaying admission
// indefinitely. The final scan and every periodic scan ignore the hint.
fn until_local(initial:u8,armed:bool,draining:bool,hinted:bool,warm:bool)->(out:u8)
    requires initial<32,
    ensures out<=31, armed ==> out==0, (draining||hinted) ==> out<=1,
{
    // A successful preferred steal leaves the draining flag intact.
    // If the attempt misses, the local scan proceeds immediately.
    if prefer_peer(armed,initial,draining,warm) {
        let resumed=next_turn(initial);
        let priority=prefer_peer(false,resumed,draining,warm);
        let local=scan_local(false,draining,hinted);
        assert(!priority && local);
        return 1;
    }
    let mut turns=initial;
    let mut ticks=0u8;
    while !scan_local(scan_peers(armed,turns),draining,hinted)
        invariant turns<32, ticks<=31, (armed||draining||hinted) ==> ticks==0,
            turns>0 ==> ticks<turns,
        decreases if turns==0 {0int} else {32-turns},
    {
        turns=next_turn(turns);
        ticks+=1;
    }
    ticks
}
}

verus! {
// Under continuous local demand, a worker with room must offer a
// peer scan after a complete busy cycle. At startup we tolerate one
// cold local admission before counting the first full cycle.
pub fn until_peer(initial:u8,local_wins:bool,mut warm:bool)->(ticks:u8)
    requires initial<32,
    ensures ticks<=33,
{
    let mut t=initial;
    let mut ticks=0u8;
    if t==0 && !warm {
        let priority=prefer_peer(false,t,true,warm);
        assert(!priority);
        t=next_turn(t);
        ticks+=1;
    }
    while !scan_peers(false,t)
        invariant t<32,ticks<=32,t>0 ==> ticks<=t,t==0 ==> warm,
        decreases if t==0 {0int} else {32-t},
    {
        t=next_turn(t);
        warm=warm || t==0;
        ticks+=1;
    }
    let local=scan_local(true,false,false); assert(local);
    let priority=prefer_peer(false,t,true,warm); assert(!priority);
    if local_wins {
        let second=next_turn(t);
        let first=prefer_peer(false,second,true,warm);
        let full=scan_peers(false,second); assert(first && !full);
        ticks+=1;
    }
    ticks
}

fn final_scan(turn:u8,draining:bool,hinted:bool)
    requires turn<32,
{
    let remote=prefer_peer(true,turn,draining,true);
    let check=scan_peers(true,turn);
    let local=scan_local(check,draining,hinted);
    assert(!remote && check && local);
}
}
