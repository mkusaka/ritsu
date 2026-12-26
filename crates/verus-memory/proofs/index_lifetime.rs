// Compose one full ownership path with real vstd atomics. The environment
// can close after storage. Otherwise the owner or a thief wins the claim.
include!("index_atomic.rs");
include!("../src/box_extract.rs");
use vstd::atomic::PAtomicPtr;
use vstd::raw_ptr::{allocate,deallocate,ptr_mut_read,ptr_mut_write};
use vstd::layout::layout_for_type_is_valid;
verus! {
fn snapshot(word:u64)->(b:[u8;8])
    ensures encoded(b)==word,
{
    let v=u64_to_le_bytes(word);
    let b=[v[0],v[1],v[2],v[3],v[4],v[5],v[6],v[7]];
    proof {
        assert(v@ =~= b@);
        word_roundtrip(word,b);
    }
    b
}

fn lifecycle<T>(value:T, close:bool, steal:bool)->(out:(T,bool))
    requires vstd::layout::size_of::<T>()>0,
    ensures out.0==value, out.1 == !close,
{
    layout_for_type_is_valid::<T>();
    let size=core::mem::size_of::<T>();
    let align=core::mem::align_of::<T>();
    let (raw,Tracked(region),Tracked(free))=allocate(size,align);
    let tracked mut owned=region.into_typed::<T>(raw.addr());
    let ptr=raw as *mut T;
    ptr_mut_write(ptr,Tracked(&mut owned),value);
    proof { owned.is_nonnull(); }
    let empty=core::ptr::null_mut::<T>();
    let (cell,Tracked(mut slot))=PAtomicPtr::new(empty);
    let b=[0u8;8];
    let (queue,Tracked(mut word))=PAtomicU64::new(u64_from_le_bytes(&b));
    let (mask,Tracked(mut bits))=PAtomicU8::new(127);
    let ghost initial=Map::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8],|i:u8|Phase::Free);
    proof {
        partition_initial();
        assert(plain(b) =~= b);
    }
    let seen=mask.load(Tracked(&bits));
    let attempt=reserve_attempt(&mask,Tracked(&mut bits),seen,Ghost(b),Ghost(initial));
    let id=attempt.unwrap().unwrap();
    let ghost reserved=initial.insert(id,Phase::Reserved);
    let old=box_swap!(put cell,ptr,sc verus_exec_expr!(Tracked(&mut slot)));
    assert(old==empty);
    proof { pointer_cut(bits.value(),plain(b),reserved,id,Phase::Initialized); }
    let ghost prepared=reserved.insert(id,Phase::Initialized);
    let ghost state=(bits.value(),prepared);
    if close {
        let first=close_attempt(&queue,Tracked(&mut word),b,Ghost(state),Ghost(b),Ghost(bits.value()),Ghost(prepared));
        assert(first==Ok::<bool,u64>(true));
    }
    let actual=snapshot(queue.load(Tracked(&word)));
    proof {
        if close {
            let x=choose|x:[u8;8]| #[trigger] encoded(x)==word.value()
                && live_word(bits.value(),x,prepared) && closed(x) && ids(x)==ids(b);
            injective(x,actual);
            projection(actual);
        } else {
            injective(b,actual);
        }
        assert(len(actual)==0 && closed(actual)==close);
    }
    let sent=publish_attempt(&queue,Tracked(&mut word),actual,id,!steal,
        Ghost(state),Ghost(actual),Ghost(bits.value()),Ghost(prepared)).unwrap();
    assert(sent==!close);
    let ghost published=prepared.insert(id,Phase::Published);
    let ghost returned=prepared.insert(id,Phase::Returned);
    if sent {
        let observed=snapshot(queue.load(Tracked(&word)));
        proof {
            let x=choose|x:[u8;8]| #[trigger] encoded(x)==word.value()
                && live_word(bits.value(),x,published)
                && !closed(x) && (!steal || !blocked(x)) && len(x)==len(actual)+1;
            injective(x,observed);
        }
        let result=claim_attempt(&queue,Tracked(&mut word),observed,steal,
            Ghost(observed),Ghost(bits.value()),Ghost(published)).unwrap();
        assert(result==Some(id));
    }
    let end=snapshot(queue.load(Tracked(&word)));
    let claimed=box_swap!(take cell,T,sc verus_exec_expr!(Tracked(&mut slot)));
    assert(claimed==ptr);
    proof {
        if sent {
            let claimed_slots=published.insert(id,Phase::Claimed);
            let x=choose|x:[u8;8]| #[trigger] encoded(x)==word.value()
                && live_word(bits.value(),x,claimed_slots) && len(x)==0;
            injective(x,end);
            pointer_cut(bits.value(),plain(end),claimed_slots,id,Phase::Returned);
            assert(claimed_slots.insert(id,Phase::Returned) =~= returned);
        } else {
            injective(actual,end);
        }
        assert(len(end)==0);
    }
    release_slot(&mask,Tracked(&mut bits),id,Ghost(end),Ghost(returned));
    proof {
        assert(returned.insert(id,Phase::Free) =~= initial);
        assert forall|i:u8| i<7 implies #[trigger] free_bit(bits.value(),i) by {
            assert(initial[i]==Phase::Free);
        }
    }
    let restored=mask.load(Tracked(&bits));
    proof {
        assert(free_bit(restored,0));
        assert(free_bit(restored,1));
        assert(free_bit(restored,2));
        assert(free_bit(restored,3));
        assert(free_bit(restored,4));
        assert(free_bit(restored,5));
        assert(free_bit(restored,6));
        assert(restored==127u8) by(bit_vector)
            requires restored<128u8, restored & (1u8 << 0u8) != 0u8, restored & (1u8 << 1u8) != 0u8,
                restored & (1u8 << 2u8) != 0u8, restored & (1u8 << 3u8) != 0u8,
                restored & (1u8 << 4u8) != 0u8, restored & (1u8 << 5u8) != 0u8, restored & (1u8 << 6u8) != 0u8;
    }
    let result=ptr_mut_read(claimed,Tracked(&mut owned));
    let tracked bytes=owned.into_raw();
    deallocate(claimed as *mut u8,size,align,Tracked(bytes),Tracked(free));
    (result,sent)
}
}
