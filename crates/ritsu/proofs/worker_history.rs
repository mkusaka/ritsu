// A selected slot shares a FIFO with up to six other jobs. Every peer that
// precedes this ticket may immediately re-enqueue at the tail.
include!("ticket_handoff.rs");
use vstd::atomic::{PAtomicU8, PermissionU8};
verus! {
pub open spec fn backlog(q:[u8;8],byte:u8)->bool {
    q[7] <= 6 && forall |i:int| 0<=i<q[7] ==> #[trigger] q[i]!=byte
}

// Project each noninterfered successful byte operation to the exact
// packed FIFO CAS. Earlier history is irrelevant to this suffix.
fn replace_word(word:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,b:[u8;8],
                send:bool,byte:u8)->(out:[u8;8])
    requires old(p).id()==word.id(),old(p).value()==enc(b),b[7]<=7,
        send ==> b[7]<7,!send ==> b[7]>0,
    ensures final(p).id()==word.id(),final(p).value()==enc(out),out[7]<=7,
        send ==> out[7]==b[7]+1 && contents(out)==contents(b).push(byte),
        !send ==> out[7]+1==b[7] && contents(b)==seq![b[0]]+contents(out),
{
    let ghost h=History{accepted:contents(b),delivered:seq![],sealed:false};
    assert(represents(b,h));
    let op=if send { Request::Send(byte) } else { Request::Receive };
    let current=decode_fifo(word.load(Tracked(p)));
    proof {
        word_roundtrip(0,b);
        word_roundtrip(0,current);
        assert(current =~= b);
    }
    let before=word_attempt(word,Tracked(p),op,current,Ghost(b),Ghost(h)).unwrap();
    if send {
        let sent=send_status(before,byte);
        assert(sent.is_ok());
    } else {
        let received=receive_status(before);
        assert(received==Ok::<u8,RecvError>(b[0]));
    }
    let next=decode_fifo(word.load(Tracked(p)));
    proof {
        let after=choose|after:[u8;8]| #[trigger] enc(after)==p.value()
            && represents(after,committed(h,op,b));
        word_roundtrip(0,after);
        word_roundtrip(0,next);
        assert(next =~= after);
        assert(!closed(next));
        assert(contents(next).len()==next[7]);
        if send { assert(contents(next)==contents(b).push(byte)); }
        else { assert(contents(b)==seq![b[0]]+contents(next)); }
    }
    next
}

// Even under continuous peer re-enqueue the rank of our published byte
// decreases on each successful dequeue. The owner performs at most 7.
pub open spec fn packet(b:[u8;8])->u64 { spec_u64_from_le_bytes(b@) }
fn rotate(fifo:&PAtomicU64, Tracked(tickets):Tracked<&mut PermissionU64>,q:[u8;8],target:usize,byte:u8,shards:usize,cursor:&mut usize)->(out:[u8;8])
    requires backlog(q,byte), *old(cursor)<shards, target<shards,
        old(tickets).id()==fifo.id(),old(tickets).value()==enc(q),
    ensures backlog(out,byte), *final(cursor)<shards, out[7]==q[7],
        final(tickets).id()==fifo.id(),final(tickets).value()==enc(out),
{
    let mut ahead=q[7];
    let ghost mut visits=0int;
    let mut live=replace_word(fifo,Tracked(tickets),q,true,byte);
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
            tickets.id()==fifo.id(),tickets.value()==enc(live),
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
        let tail=replace_word(fifo,Tracked(tickets),live,false,0);
        let next=replace_word(fifo,Tracked(tickets),tail,true,peer);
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
    let suffix=replace_word(fifo,Tracked(tickets),live,false,0);
    proof {
        assert forall |i:int| 0<=i<suffix[7] implies #[trigger] suffix[i]!=byte by {
            assert(contents(suffix)[i]==suffix[i]);
            assert(contents(live)[i+1]==live[i+1]);
            assert(contents(suffix)[i]==contents(live)[i+1]);
        }
    }
    suffix
}

pub fn notify(gate:&PAtomicU8, Tracked(perm):Tracked<&mut PermissionU8>)->(out:bool)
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

pub fn service(gate:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,
        fifo:&PAtomicU64,Tracked(tickets):Tracked<&mut PermissionU64>,q:[u8;8], target:usize, byte:u8, shards:usize, cursor:&mut usize,already_owed:bool)->(out:[u8;8])
    requires old(tickets).id()==fifo.id(),old(tickets).value()==packet(q),
        old(perm).id()==gate.id(), old(perm).value()==(if already_owed {1u8}else{0u8}), backlog(q,byte), target<shards, *old(cursor)<shards,
    ensures final(tickets).id()==fifo.id(),final(tickets).value()==packet(out),
        final(perm).id()==gate.id(), final(perm).value()==0,
            backlog(out,byte), *final(cursor)<shards, out[7]==q[7],
{
    if !already_owed {
        let first=notify(gate,Tracked(perm));
        assert(first);
        let duplicate=notify(gate,Tracked(perm));
        assert(!duplicate);
    }
    let next=rotate(fifo,Tracked(tickets),q,target,byte,shards,cursor);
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
pub fn retire(gate:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,
        fifo:&PAtomicU64,Tracked(tickets):Tracked<&mut PermissionU64>,q:[u8;8], target:usize, byte:u8, shards:usize, cursor:&mut usize,debt:bool,free:&mut Vec<usize>)->(out:[u8;8])
    requires old(tickets).id()==fifo.id(),old(tickets).value()==packet(q),
        old(perm).id()==gate.id(), old(perm).value()==(if debt {1u8} else {0u8}), backlog(q,byte), target<shards, *old(cursor)<shards,
        old(free)@.len()==0, target as int * 7 + byte <= usize::MAX,
    ensures final(tickets).id()==fifo.id(),final(tickets).value()==packet(out),
        final(perm).id()==gate.id(),final(perm).value()==3,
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
        let after=rotate(fifo,Tracked(tickets),q,target,byte,shards,cursor);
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
    let (fifo,Tracked(mut tickets))=PAtomicU64::new(u64_from_le_bytes(&q));
    let mut i=0usize;
    let mut free=Vec::new();
    free.push(slot);
    let (mut stale,Tracked(mut old))=PAtomicU8::new(RETIRED);
    while i<trace.len()
        invariant tickets.id()==fifo.id(),tickets.value()==packet(q),
            i<=trace.len(), backlog(q,byte), cursor<shards, target<shards, slot==target as int*7+byte, q[7]==initial[7],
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
            invariant tickets.id()==fifo.id(),tickets.value()==packet(q),
                turns<=polls, backlog(q,byte), cursor<shards, target<shards, slot==target as int*7+byte, q[7]==initial[7],
                current.id()==fresh.id(), current.value()==0,
                old.id()==stale.id(), old.value()==3,
            decreases polls-turns,
        {
            q=service(&fresh,Tracked(&mut current),&fifo,Tracked(&mut tickets),q,target,byte,shards,&mut cursor,false);
            let late=notify(&stale,Tracked(&mut old));
            assert(!late);
            turns+=1;
        }
        q=service(&fresh,Tracked(&mut current),&fifo,Tracked(&mut tickets),q,target,byte,shards,&mut cursor,false);
        claim_during_poll(&fresh,Tracked(&mut current),debt);
        q=retire(&fresh,Tracked(&mut current),&fifo,Tracked(&mut tickets),q,target,byte,shards,&mut cursor,debt,&mut free);
        stale=fresh;
        proof { old=current; }
        i+=1;
    }
    q
}
}

verus! {
// Sparse dispatch after the last other slot has drained. A claimed wake
// may publish only after the gate retires. In either order the owner
// probes exactly one packed FIFO and consumes the same physical ID.
fn last_slot(q:[u8;8],last:usize,capacity:usize,shards:usize,cursor:usize,late:bool)
    ->(out:(usize,usize))
    requires last<capacity,last<shards as int*7,shards>8,cursor<shards,q[7]==0,
    ensures out.0==last,out.1<shards,
{
    let (gate,Tracked(mut perm))=PAtomicU8::new(IDLE);
    let (fifo,Tracked(mut tickets))=PAtomicU64::new(u64_from_le_bytes(&q));
    let first=notify(&gate,Tracked(&mut perm));
    assert(first);
    let (target,byte)=routes::locate(last);
    let mut draining=false;
    let mut free=Vec::new();
    let mut live=1usize;
    if late {
        draining=quarantine(gate.swap(Tracked(&mut perm),RETIRED));
        finish_slot(last,draining,&mut live,&mut free);
        assert(draining && free@.len()==0 && live==0);
    }
    let ready=replace_word(&fifo,Tracked(&mut tickets),q,true,byte);
    assert(contents(ready)[0]==byte);
    assert(contents(ready)[0]==ready[0]);
    assert(ready[0]==byte);
    let ghost used=set![last];
    assert(used.len()==1);
    assert(routes::covers(used,shards));
    let (probe,resume)=routes::singleton_route(capacity-1,capacity,last,live>0,draining,
        shards,cursor,Ghost(used)).unwrap();
    assert(used.contains(last));
    assert(probe==target);
    let selected=routes::restore(probe,ready[0]);
    let empty=replace_word(&fifo,Tracked(&mut tickets),ready,false,0);
    assert(empty[7]==0);
    let stale=discard_stale(selected,&mut draining,&mut free);
    if stale {
        assert(late && free@==seq![last] && !draining);
        let repeated=notify(&gate,Tracked(&mut perm));
        assert(!repeated);
    } else {
        assert(!late && live==1 && free@.len()==0);
        let old=gate.swap(Tracked(&mut perm),IDLE);
        assert(old==QUEUED);
    }
    (selected,resume)
}
}
