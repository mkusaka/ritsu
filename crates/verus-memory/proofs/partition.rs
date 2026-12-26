// Ownership invariant at successful atomic cuts. This uses the exact
// executable mask and byte FIFO decisions from BoxQueue.
include!("box_queue.rs");

verus! {

enum Phase { Free, Reserved, Initialized, Published, Claimed, Returned }

spec fn free_bit(bits:u8, i:u8) -> bool { bits & (1u8 << i) != 0 }

spec fn partition(bits:u8, fifo:[u8;8], slots:Map<u8,Phase>) -> bool {
    &&& bits < 128
    &&& fifo[7] < 8
    &&& contents(fifo).no_duplicates()
    &&& forall |i:u8| contents(fifo).to_set().contains(i) ==> i < 7
    &&& forall |i:u8| i < 7 ==> slots.dom().contains(i)
    &&& forall |i:u8| i < 7 ==> (
        (#[trigger] slots[i] == Phase::Free <==> free_bit(bits,i))
        && (slots[i] == Phase::Published <==> contents(fifo).to_set().contains(i)))
}

proof fn partition_initial()
    ensures partition(127, [0u8,0,0,0,0,0,0,0], Map::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8], |i:u8|Phase::Free)),
{
    assert(contents([0u8,0,0,0,0,0,0,0]) =~= Seq::<u8>::empty());
    assert forall |i:u8| i < 7 implies #[trigger] free_bit(127, i) by {
        assert(127u8 & (1u8 << i) != 0u8) by(bit_vector) requires i < 7u8;
    }
}

proof fn preserve(bits:u8, fifo:[u8;8], slots:Map<u8,Phase>,
                  remaining:u8, after:[u8;8], id:u8, phase:Phase)
    requires
        partition(bits,fifo,slots), id < 7, remaining < 128,
        after[7] < 8, contents(after).no_duplicates(),
        forall |b:u8| contents(after).to_set().contains(b) ==> b < 7,
        free_bit(remaining,id) <==> phase == Phase::Free,
        contents(after).to_set().contains(id) <==> phase == Phase::Published,
        forall |b:u8| b < 7 && b != id ==> (
            #[trigger] free_bit(remaining,b) == free_bit(bits,b)
            && contents(after).to_set().contains(b) == contents(fifo).to_set().contains(b)),
    ensures partition(remaining, after, slots.insert(id,phase)),
{
    assert forall |i:u8| i < 7 implies (
        slots.insert(id,phase).dom().contains(i)
        && (#[trigger] slots.insert(id,phase)[i] == Phase::Free <==> free_bit(remaining,i))
        && (slots.insert(id,phase)[i] == Phase::Published <==> contents(after).to_set().contains(i))) by {
        assert(slots.dom().contains(i));
        if i != id {
            assert(slots[i] == slots.insert(id,phase)[i]);
            assert(free_bit(remaining,i) == free_bit(bits,i));
            assert(contents(after).to_set().contains(i) == contents(fifo).to_set().contains(i));
        }
    }
}

fn reserve_cut(bits:u8, Ghost(fifo):Ghost<[u8;8]>, Ghost(slots):Ghost<Map<u8,Phase>>)
    -> (out:(u8,u8))
    requires partition(bits,fifo,slots), bits != 0,
    ensures out.0 < 7, slots[out.0] == Phase::Free,
        out == choose_slot(bits),
        partition(out.1,fifo,slots.insert(out.0,Phase::Reserved)),
{
    let (id, remaining) = select(bits);
    proof {
        selection(bits);
        assert(remaining < bits);
        assert(remaining | (1u8 << id) == bits);
        assert(bits & (1u8 << id) != 0u8) by(bit_vector)
            requires remaining | (1u8 << id) == bits, id < 7u8;
        assert forall |b:u8| b < 7 && b != id implies
            #[trigger] free_bit(remaining,b) == free_bit(bits,b) by {
            assert((remaining & (1u8 << b)) == (bits & (1u8 << b))) by(bit_vector)
                requires remaining | (1u8 << id) == bits, b != id;
        }
        assert(slots[id] == Phase::Free);
        preserve(bits,fifo,slots,remaining,fifo,id,Phase::Reserved);
    }
    (id,remaining)
}

// The caller supplies the exclusive reservation or claim and the atomic
// exchange contract. The intervening phases cannot publish a second ticket.
proof fn pointer_cut(bits:u8, fifo:[u8;8], slots:Map<u8,Phase>, id:u8, phase:Phase)
    requires partition(bits,fifo,slots), id < 7,
        (slots[id] == Phase::Reserved && phase == Phase::Initialized)
        || (slots[id] == Phase::Claimed && phase == Phase::Returned),
    ensures partition(bits,fifo,slots.insert(id,phase)),
{
    preserve(bits,fifo,slots,bits,fifo,id,phase);
}

fn publish_cut(fifo:[u8;8], id:u8, Ghost(bits):Ghost<u8>, Ghost(slots):Ghost<Map<u8,Phase>>) -> (out:[u8;8])
    requires partition(bits,fifo,slots), id < 7, slots[id] == Phase::Initialized,
    ensures partition(bits,out,slots.insert(id,Phase::Published)),
        contents(out) == contents(fifo).push(id),
{
    proof {
        let existing = contents(fifo).to_set();
        let all = set![0u8,1u8,2u8,3u8,4u8,5u8,6u8];
        assert(all.len() == 7);
        assert forall |b:u8| existing.insert(id).contains(b) implies #[trigger] all.contains(b) by {
            assert(b < 7);
        }
        vstd::set_lib::lemma_len_subset(existing.insert(id),all);
        contents(fifo).unique_seq_to_set();
        assert(existing.insert(id).len() == existing.len() + 1);
        assert(contents(fifo).len() == fifo[7]);
    }
    let out = append(fifo,id);
    proof {
        contents(fifo).lemma_push_to_set_commute(id);
        assert(contents(out).no_duplicates());
        preserve(bits,fifo,slots,bits,out,id,Phase::Published);
    }
    out
}

fn claim_cut(fifo:[u8;8], Ghost(bits):Ghost<u8>, Ghost(slots):Ghost<Map<u8,Phase>>) -> (out:[u8;8])
    requires partition(bits,fifo,slots), fifo[7] > 0,
    ensures partition(bits,out,slots.insert(fifo[0],Phase::Claimed)), slots[fifo[0]] == Phase::Published,
        contents(fifo) == seq![fifo[0]] + contents(out),
{
    let out = remove(fifo);
    proof {
        let id = fifo[0];
        assert(contents(fifo)[0] == id);
        assert(contents(fifo).to_set().contains(id));
        assert forall |i:int| 0 <= i < contents(out).len() implies
            #[trigger] contents(out)[i] == contents(fifo)[i+1] by {}
        assert(contents(out).no_duplicates());
        assert(!contents(out).to_set().contains(id));
        assert(contents(fifo).to_set() =~= contents(out).to_set().insert(id));
        assert forall |b:u8| contents(out).to_set().contains(b) implies b < 7 by {
            assert(contents(fifo).to_set().contains(b));
        }
        assert(id < 7);
        assert(slots[id] == Phase::Published);
        preserve(bits,fifo,slots,bits,out,id,Phase::Claimed);
    }
    out
}

fn return_cut(bits:u8, id:u8, Ghost(fifo):Ghost<[u8;8]>, Ghost(slots):Ghost<Map<u8,Phase>>) -> (out:u8)
    requires partition(bits,fifo,slots), id < 7, slots[id] == Phase::Returned,
    ensures partition(out,fifo,slots.insert(id,Phase::Free)),
        out == bits | (1u8 << id),
{
    let remaining = bits | released(id);
    proof {
        assert(remaining < 128u8 && remaining & (1u8 << id) != 0u8) by(bit_vector)
            requires remaining == bits | (1u8 << id), bits < 128u8, id < 7u8;
        assert forall |b:u8| b < 7 && b != id implies
            #[trigger] free_bit(remaining,b) == free_bit(bits,b) by {
            assert((remaining & (1u8 << b)) == (bits & (1u8 << b))) by(bit_vector)
                requires remaining == bits | (1u8 << id), b != id;
        }
        preserve(bits,fifo,slots,remaining,fifo,id,Phase::Free);
    }
    remaining
}
}
