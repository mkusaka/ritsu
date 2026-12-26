mod routes {
    include!("ticket_route.rs");
}

// The queue transition harness includes its own main and the vstd prelude.
include!("../../verus-memory/proofs/word_cas.rs");
include!("../src/ticket_owner.rs");
macro_rules! check_gate {
    ($i:item $q:item $r:item
     fn publish_wake($p:ident: u8) -> bool $publication:block
     fn quarantine($v:ident: u8) -> bool $quarantine:block) => {
        verus! {
            $i
            $q
            $r
            fn publish_wake($p: u8) -> (out: bool)
                ensures out <==> $p == 0,
            $publication
            fn quarantine($v: u8) -> (out: bool)
                ensures out <==> $v == 1,
            $quarantine
        }
    }
}
gate_steps!(check_gate);

macro_rules! check_owner {
    (fn admit($f:ident: &mut Vec<usize>) -> Option<usize> $admit:block
     fn finish_slot($id:ident: usize, $wait:ident: bool, $n:ident: &mut usize, $s:ident: &mut Vec<usize>) $finish:block
     fn discard_stale($slot:ident: usize, $d:ident: &mut bool, $v:ident: &mut Vec<usize>) -> bool $discard:block) => {
        verus! {
            fn admit($f: &mut Vec<usize>) -> (out: Option<usize>)
                ensures
                    old($f)@.len() == 0 ==> out.is_none() && final($f)@ == old($f)@,
                    old($f)@.len() > 0 ==> out == Some(old($f)@.last()) && final($f)@ == old($f)@.drop_last(),
            $admit

            fn finish_slot($id: usize, $wait: bool, $n: &mut usize, $s: &mut Vec<usize>)
                requires *old($n) > 0,
                ensures *final($n) + 1 == *old($n),
                    final($s)@ == (if $wait { old($s)@ } else { old($s)@.push($id) }),
            $finish

            fn discard_stale($slot: usize, $d: &mut bool, $v: &mut Vec<usize>) -> (out: bool)
                ensures out == *old($d), !*final($d),
                    final($v)@ == (if out { old($v)@.push($slot) } else { old($v)@ }),
            $discard
        }
    }
}
owner_steps!(check_owner);

verus! {
// Linearization of fetch_or and swap. The return value drives exactly
// the same branch as in the AcqRel implementation.
fn wake(previous: u8) -> (out: (u8,bool))
    requires previous <= 3,
    ensures
        out.1 <==> previous == 0,
        previous < 2 ==> out.0 == 1,
        previous >= 2 ==> out.0 == 3 && !out.1,
{
    let updated = previous | QUEUED;
    assert(QUEUED == 1);
    assert(previous <= 3 && QUEUED == 1 ==> (
        (previous < 2 ==> (previous | QUEUED) == 1) &&
        (previous >= 2 ==> (previous | QUEUED) == 3)
    )) by (bit_vector);
    (updated, publish_wake(previous))
}

// Service a successful append at any position behind up to six peers.
// All earlier deliveries are projected away, with no further appends.
fn serve(mut queue: [u8; 8], byte: u8) -> (out: u8)
    requires queue[7] < 7,
    ensures out == byte,
{
    queue = append(queue, byte);
    assert(contents(queue).last() == byte);
    while queue[7] > 1
        invariant
            1 <= queue[7] <= 7,
            contents(queue).last() == byte,
        decreases queue[7],
    {
        let next = remove(queue);
        assert(contents(queue)[queue[7] - 1] == contents(next)[next[7] - 1]);
        queue = next;
    }
    let delivered = queue[0];
    assert(contents(queue)[0] == queue@[0]);
    let empty = remove(queue);
    assert(empty[7] == 0);
    delivered
}
}

verus! {
// With a fresh claim, every pending peer owns a different local
// byte. No committed byte belongs to this new claim.
pub closed spec fn valid_peers(peers: [u8; 8], id: usize) -> bool {
    &&& peers[7] <= 7
    &&& contents(peers).no_duplicates()
    &&& !contents(peers).to_set().contains((id % 7) as u8)
    &&& forall |b:u8| contents(peers).to_set().contains(b) ==> b < 7
}

proof fn has_capacity(peers: [u8; 8], id: usize)
    requires valid_peers(peers, id),
    ensures peers[7] < 7,
{
    let existing = contents(peers).to_set();
    let next = (id % 7) as u8;
    let slots = set![0u8, 1u8, 2u8, 3u8, 4u8, 5u8, 6u8];
    assert(slots.len() == 7);
    assert forall |b: u8| existing.insert(next).contains(b) implies #[trigger] slots.contains(b) by {
        assert(b < 7);
    }
    vstd::set_lib::lemma_len_subset(existing.insert(next), slots);
    contents(peers).unique_seq_to_set();
    assert(existing.insert(next).len() == existing.len() + 1);
    assert(contents(peers).len() == peers[7]);
}

// A fresh generation starts with an empty gate. Bind the returned slot
// to the identity actually popped from an arbitrary free-list prefix.
pub fn start_ticket(free: &mut Vec<usize>, peers: [u8; 8]) -> (out: usize)
    requires old(free)@.len() > 0, valid_peers(peers, old(free)@.last()),
    ensures out == old(free)@.last(), final(free)@ == old(free)@.drop_last(),
{
    let id = admit(free).unwrap();
    let (shard, byte) = routes::locate(id);
    let (gate, publish) = wake(IDLE);
    assert(publish);
    let (queued, duplicate) = wake(gate);
    assert(!duplicate && queued == QUEUED);
    proof { has_capacity(peers, id); }
    let received = serve(peers, byte);
    let resolved = routes::restore(shard, received);
    let mut waiting = false;
    let stale = discard_stale(resolved, &mut waiting, free);
    assert(!stale);
    resolved
}

// schedule=0 has no wake before retirement. 1 commits before retirement.
// 2 claims, stalls, and publishes only after the guard has retired the slot.
pub fn finish_ticket(id: usize, schedule: u8, live: &mut usize, free: &mut Vec<usize>) -> (old_signal: u8)
    requires schedule <= 2, *old(live) > 0, !old(free)@.contains(id),
    ensures *final(live) + 1 == *old(live), final(free)@ == old(free)@.push(id), old_signal == 3,
{
    let (shard, byte) = routes::locate(id);
    // Owner begin swapped the queued byte back to IDLE before polling.
    let mut queue = [0u8; 8];
    let gate = if schedule != 0 {
        let (gate, owed) = wake(IDLE);
        assert(owed);
        if schedule == 1 {
            queue = append(queue, byte);
        }
        let (gate, extra) = wake(gate);
        assert(!extra);
        gate
    } else {
        IDLE
    };
    let mut waiting = quarantine(gate);
    finish_slot(id, waiting, live, free);
    let (old_gate, late) = wake(RETIRED);
    assert(!late);
    if schedule != 0 {
        assert(waiting && !free@.contains(id));
        if schedule == 2 {
            queue = append(queue, byte);
        }
        assert(queue[7] == 1 && contents(queue)[0] == byte);
        let received = queue[0];
        assert(contents(queue)[0] == queue@[0]);
        queue = remove(queue);
        let retired_id = routes::restore(shard, received);
        let discarded = discard_stale(retired_id, &mut waiting, free);
        assert(discarded && retired_id == id);
    }
    assert(queue[7] == 0 && !waiting);
    assert(free@ == old(free)@.push(id));

    old_gate
}

// A new Arc has its own gate. A retained reference to the old Arc
// can neither queue the reused index nor suppress its initial wake.
pub fn reuse_ticket(free: &mut Vec<usize>, old_gate: u8) -> (id: usize)
    requires old(free)@.len() > 0, 2 <= old_gate <= 3,
    ensures id == old(free)@.last(), final(free)@ == old(free)@.drop_last(),
{
    let replacement = admit(free).unwrap();
    let (_, stale) = wake(old_gate);
    let (_, fresh) = wake(IDLE);
    assert(!stale && fresh);
    replacement
}
}
