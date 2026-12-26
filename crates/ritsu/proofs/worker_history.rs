// A selected slot shares a FIFO with up to six other jobs. Every peer that
// precedes this ticket may immediately re-enqueue at the tail.
include!("ticket_handoff.rs");
use vstd::atomic::{PAtomicU8, PermissionU8};
verus! {
pub open spec fn backlog(q:[u8;8],byte:u8)->bool {
    q[7] <= 6 && forall |i:int| 0<=i<q[7] ==> #[trigger] q[i]!=byte
}

// Even under continuous peer re-enqueue the rank of our published byte
// decreases on each successful dequeue. The owner performs at most 7.
fn rotate(q:[u8;8],target:usize,byte:u8,shards:usize,cursor:&mut usize)->(out:[u8;8])
    requires backlog(q,byte), *old(cursor)<shards, target<shards,
    ensures backlog(out,byte), *final(cursor)<shards, out[7]==q[7],
{
    let mut ahead=q[7];
    let ghost mut visits=0int;
    let mut live=append(q,byte);
    proof {
        assert(contents(live)[q[7] as int]==byte);
        assert forall|i:int| 0<=i<=q[7] implies
            (#[trigger] live[i]==byte <==> i==q[7]) by {
            assert(contents(live)[i]==live[i]);
            if i<q[7] {
                assert(contents(q)[i]==q[i]);
            }
        }
    }
    while ahead>0
        invariant
            visits<= (q[7] - ahead) * shards,
            backlog(q,byte), *cursor<shards, target<shards, ahead<=q[7], live[7]==q[7]+1,
            forall |i:int| 0<=i<=q[7] ==> (#[trigger] live[i]==byte <==> i==ahead),
        decreases ahead,
    {
        let (resume,inspected)=routes::reach(*cursor,target,shards);
        *cursor=resume;
        proof { visits=visits+inspected; }
        let peer=live[0];
        assert(peer!=byte);
        let tail=remove(live);
        let next=append(tail,peer);
        proof {
            assert forall|i:int| 0<=i<=q[7] implies
                (#[trigger] next[i]==byte <==> i+1==ahead) by {
                assert(contents(next)[i]==next[i]);
                if i<q[7] {
                    assert(contents(live)[i+1]==live[i+1]);
                    assert(contents(tail)[i]==contents(live)[i+1]);
                    assert(contents(next)[i]==contents(tail)[i]);
                } else {
                    assert(contents(next)[i]==peer);
                }
            }
        }
        live=next;
        assert((q[7]-ahead)*shards+shards==(q[7]-(ahead-1))*shards) by(nonlinear_arith);
        ahead-=1;
    }
    let (resume,inspected)=routes::reach(*cursor,target,shards);
    *cursor=resume;
    assert(visits+inspected<=7*shards) by(nonlinear_arith)
        requires 0<shards, visits<=q[7]*shards, q[7]<=6, inspected<=shards;
    assert(live[0]==byte);
    let suffix=remove(live);
    proof {
        assert forall |i:int| 0<=i<suffix[7] implies #[trigger] suffix[i]!=byte by {
            assert(contents(suffix)[i]==suffix[i]);
            assert(contents(live)[i+1]==live[i+1]);
            assert(contents(suffix)[i]==contents(live)[i+1]);
        }
    }
    suffix
}

fn notify(gate:&PAtomicU8, Tracked(perm):Tracked<&mut PermissionU8>)->(out:bool)
    requires old(perm).id()==gate.id(), old(perm).value()<=3,
    ensures final(perm).id()==gate.id(),
        out == (old(perm).value()==0),
        final(perm).value()==(if old(perm).value() < 2 {1u8} else {3u8}),
{
    let previous=gate.fetch_or(Tracked(perm),QUEUED);
    assert((previous|1u8)==(if previous<2u8 {1u8} else {3u8})) by(bit_vector)
        requires previous<=3u8;
    publish_wake(previous)
}

pub fn service(gate:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,q:[u8;8], target:usize, byte:u8, shards:usize, cursor:&mut usize)->(out:[u8;8])
    requires old(perm).id()==gate.id(), old(perm).value()==0, backlog(q,byte), target<shards, *old(cursor)<shards,
    ensures final(perm).id()==gate.id(), final(perm).value()==0,
            backlog(out,byte), *final(cursor)<shards, out[7]==q[7],
{
    let first=notify(gate,Tracked(perm));
    let duplicate=notify(gate,Tracked(perm));
    assert(first && !duplicate);
    let next=rotate(q,target,byte,shards,cursor);
    let old=gate.swap(Tracked(perm),IDLE);
    assert(old==QUEUED);
    next
}

pub fn claim_during_poll(gate:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,debt:bool)
    requires old(perm).id()==gate.id(), old(perm).value()==0,
    ensures final(perm).id()==gate.id(), final(perm).value()==(if debt {1u8} else {0u8}),
{
    if debt {
        let owed=notify(gate,Tracked(perm));
        assert(owed);
    }
}

// A publication claimed before retirement can arrive after the swap.
// Reuse waits for its stale dequeue. Later claims cannot create debt.
pub fn retire(gate:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,q:[u8;8], target:usize, byte:u8, shards:usize, cursor:&mut usize,debt:bool,free:&mut Vec<usize>)->(out:[u8;8])
    requires old(perm).id()==gate.id(), old(perm).value()==(if debt {1u8} else {0u8}), backlog(q,byte), target<shards, *old(cursor)<shards,
        old(free)@.len()==0, target as int * 7 + byte <= usize::MAX,
    ensures final(perm).id()==gate.id(),final(perm).value()==3,
        backlog(out,byte), *final(cursor)<shards, out[7]==q[7], final(free)@==seq![(target as int*7+byte) as usize],
{
    let slot=routes::restore(target,byte);
    let mut draining=quarantine(gate.swap(Tracked(perm),RETIRED));
    let mut live=1usize;
    finish_slot(slot,draining,&mut live,free);
    let late=notify(gate,Tracked(perm));
    assert(!late && live==0);
    if debt {
        assert(draining && free@.len()==0);
        let after=rotate(q,target,byte,shards,cursor);
        let stale=discard_stale(slot,&mut draining,free);
        assert(stale && !draining);
        after
    } else { q }
}

fn history(initial:[u8;8], target:usize, byte:u8, shards:usize, mut cursor:usize,trace:Vec<(usize,bool)>)->(out:[u8;8])
    requires backlog(initial,byte), target<shards, cursor<shards, byte<7, target as int*7+byte<=usize::MAX,
    ensures backlog(out,byte), out[7]==initial[7],
{
    let slot=routes::restore(target,byte);
    let mut q=initial;
    let mut i=0usize;
    let mut free=Vec::new();
    free.push(slot);
    let (mut stale,Tracked(mut old))=PAtomicU8::new(RETIRED);
    while i<trace.len()
        invariant i<=trace.len(), backlog(q,byte), cursor<shards, target<shards, slot==target as int*7+byte, q[7]==initial[7],
            free@==seq![slot], old.id()==stale.id(), 2<=old.value()<=3,
        decreases trace.len()-i,
    {
        let id=admit(&mut free).unwrap();
        assert(id==slot && free@.len()==0);
        let (fresh,Tracked(mut current))=PAtomicU8::new(IDLE);
        let lost=notify(&stale,Tracked(&mut old));
        assert(!lost);
        let (polls,debt)=trace[i];
        let mut turns=0usize;
        while turns<polls
            invariant turns<=polls, backlog(q,byte), cursor<shards, target<shards, slot==target as int*7+byte, q[7]==initial[7],
                current.id()==fresh.id(), current.value()==0,
                old.id()==stale.id(), old.value()==3,
            decreases polls-turns,
        {
            q=service(&fresh,Tracked(&mut current),q,target,byte,shards,&mut cursor);
            let late=notify(&stale,Tracked(&mut old));
            assert(!late);
            turns+=1;
        }
        q=service(&fresh,Tracked(&mut current),q,target,byte,shards,&mut cursor);
        claim_during_poll(&fresh,Tracked(&mut current),debt);
        q=retire(&fresh,Tracked(&mut current),q,target,byte,shards,&mut cursor,debt,&mut free);
        stale=fresh;
        proof { old=current; }
        i+=1;
    }
    q
}
}
