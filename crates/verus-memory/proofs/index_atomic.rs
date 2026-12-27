// One loop iteration with arbitrary interference between reading the
// word and trying a claim. In particular, the old and new epochs may
// have different slot owners even when their ticket words are equal.
include!("index_owner.rs");
use vstd::atomic::{PAtomicU64, PermissionU64};
verus! {
spec fn encoded(b:[u8;8])->u64 { spec_u64_from_le_bytes(b@) }

proof fn injective(a:[u8;8], b:[u8;8])
    requires encoded(a)==encoded(b),
    ensures a==b,
{
    word_roundtrip(0,a);
    word_roundtrip(0,b);
    assert(a =~= b);
}

spec fn matched(b:[u8;8],after:[u8;8],id:u8,steal:bool)->bool {
    &&& closed(after)==closed(b)
    &&& if steal {
        exists|i:usize| #[trigger] chosen(b,i) && b[i as int]==id
            && contents(after)==contents(b).remove(i as int)
    } else {
        len(b)>0 && raw_id(b[0])==id && contents(after)==contents(b).remove(0)
    }
}

fn claim_attempt(
    cell:&PAtomicU64, Tracked(perm):Tracked<&mut PermissionU64>,
    seen:[u8;8], steal:bool, Ghost(now):Ghost<[u8;8]>,
    Ghost(bits):Ghost<u8>, Ghost(slots):Ghost<Map<u8,Phase>>,
)->(out:Result<Option<u8>,u64>)
    requires valid(seen), live_word(bits,now,slots),
        old(perm).id()==cell.id(), old(perm).value()==encoded(now),
    ensures final(perm).id()==cell.id(),
        match out {
            Err(actual) => actual==encoded(now) && actual!=encoded(seen)
                && final(perm).value()==actual,
            Ok(None) => final(perm).value()==encoded(now)
                && (if steal {blocked(seen)} else {len(seen)==0}),
            Ok(Some(id)) => seen==now && id<7 && slots[id]==Phase::Published
                && (steal || final(perm).value()==shift(encoded(now)))
                && exists|after:[u8;8]| #[trigger] encoded(after)==final(perm).value()
                    && live_word(bits,after,slots.insert(id,Phase::Claimed))
                    && matched(now,after,id,steal) && len(after)+1==len(now),
        },
{
    let (after,result,next)=if steal {thief_equivalent(seen)} else {owner_equivalent(seen)};
    let current=u64_from_le_bytes(&seen);
    proof {
        if current==next { injective(seen,after); }
        if result.is_some() {
            if steal {
                let i=choose|i:usize| #[trigger] chosen(seen,i)
                    && result==Some(seen[i as int])
                    && contents(after)==contents(seen).remove(i as int);
                contents(seen).remove_ensures(i as int);
                if current==encoded(now) {
                    injective(seen,now);
                    remove_index(bits,now,slots,after,i as int);
                    assert(raw_id(seen[i as int])==result.unwrap());
                }
            } else {
                assert(contents(after) =~= contents(seen).remove(0));
                if current==encoded(now) {
                    injective(seen,now);
                    remove_index(bits,now,slots,after,0);
                    assert(raw_id(seen[0])==result.unwrap());
                }
            }
            assert(len(after)+1==len(seen));
            assert(current!=next);
        }
    }
    let permission=Tracked(perm);
    let outcome = index_attempt!(current,next,result,cell.compare_exchange(permission,current,next));
    proof {
        if let Ok(Some(id)) = outcome {
            assert(encoded(after)==perm.value());
            assert(live_word(bits,after,slots.insert(id,Phase::Claimed)));
            assert(len(after)+1==len(now));
            assert(matched(now,after,id,steal));
        }
    }
    outcome
}
}

verus! {
// A non-published slot stays initialized across intervening operations.
// A matching word uses the current partition, even if other cells were
// claimed and recycled after this producer took its snapshot.
fn publish_attempt(
    cell:&PAtomicU64, Tracked(perm):Tracked<&mut PermissionU64>,
    seen:[u8;8], id:u8, local:bool,
    Ghost(previous):Ghost<(u8,Map<u8,Phase>)>, Ghost(now):Ghost<[u8;8]>,
    Ghost(bits):Ghost<u8>, Ghost(slots):Ghost<Map<u8,Phase>>,
)->(out:Result<bool,u64>)
    requires live_word(previous.0,seen,previous.1), live_word(bits,now,slots),
        id<7, previous.1[id]==Phase::Initialized, slots[id]==Phase::Initialized,
        old(perm).id()==cell.id(), old(perm).value()==encoded(now),
    ensures final(perm).id()==cell.id(),
        match out {
            Err(actual) => actual==encoded(now) && actual!=encoded(seen)
                && final(perm).value()==actual,
            Ok(false) => final(perm).value()==encoded(now) && closed(seen)
                && live_word(bits,now,slots.insert(id,Phase::Returned)),
            Ok(true) => seen==now && !closed(now)
                && final(perm).value()==stamp(encoded(now),if local {(id+128) as u8} else {id})
                && exists|after:[u8;8]| #[trigger] encoded(after)==final(perm).value()
                    && live_word(bits,after,slots.insert(id,Phase::Published))
                    && !closed(after) && (local || !blocked(after))
                    && contents(after)==contents(now).push(if local {(id+128) as u8} else {id})
                    && len(after)==len(now)+1,
        },
{
    let ghost witness=if seen==now {(bits,slots)} else {previous};
    let (after,result,next)=publish_index(seen,id,local,Ghost(witness.0),Ghost(witness.1));
    let current=u64_from_le_bytes(&seen);
    proof {
        if current==next { injective(seen,after); }
        if current==encoded(now) { injective(seen,now); }
        if !result {
            preserve(bits,plain(now),slots,bits,plain(now),id,Phase::Returned);
        }
    }
    let permission=Tracked(perm);
    let outcome=index_attempt!(current,next,result,cell.compare_exchange(permission,current,next));
    proof {
        if let Ok(true) = outcome {
            assert(encoded(after)==perm.value());
            assert(live_word(bits,after,slots.insert(id,Phase::Published)));
            assert(len(after)==len(now)+1);
        }
    }
    outcome
}
}

verus! {
fn close_attempt(
    cell:&PAtomicU64, Tracked(perm):Tracked<&mut PermissionU64>,
    seen:[u8;8], Ghost(previous):Ghost<(u8,Map<u8,Phase>)>,
    Ghost(now):Ghost<[u8;8]>, Ghost(bits):Ghost<u8>, Ghost(slots):Ghost<Map<u8,Phase>>,
)->(out:Result<bool,u64>)
    requires live_word(previous.0,seen,previous.1), live_word(bits,now,slots),
        closed(seen) ==> closed(now),
        old(perm).id()==cell.id(), old(perm).value()==encoded(now),
    ensures final(perm).id()==cell.id(),
        match out {
            Err(actual) => actual==encoded(now) && actual!=encoded(seen)
                && final(perm).value()==actual,
            Ok(false) => final(perm).value()==encoded(now) && closed(now) && closed(seen),
            Ok(true) => seen==now && !closed(now)
                && exists|after:[u8;8]| #[trigger] encoded(after)==final(perm).value()
                    && live_word(bits,after,slots) && closed(after) && ids(after)==ids(now)
                    && contents(after)==contents(now),
        },
{
    let ghost witness=if seen==now {(bits,slots)} else {previous};
    let after=closed_cut(seen,Ghost(witness.0),Ghost(witness.1));
    let current=u64_from_le_bytes(&seen);
    let next=u64_from_le_bytes(&after);
    proof {
        if current==next { injective(seen,after); }
        if current==encoded(now) { injective(seen,now); }
    }
    let permission=Tracked(perm);
    let result=seen[7]<8;
    let outcome=index_attempt!(current,next,result,cell.compare_exchange(permission,current,next));
    proof {
        if let Ok(true) = outcome {
            assert(encoded(after)==perm.value());
            assert(live_word(bits,after,slots));
        }
    }
    outcome
}
}

use vstd::atomic::{PAtomicU8, PermissionU8};
verus! {
// The shared mask decision may race release, claim and recycling. Only
// the successful CAS grants the new producer a slot in the current epoch.
fn reserve_attempt(
    cell:&PAtomicU8, Tracked(perm):Tracked<&mut PermissionU8>, seen:u8,
    Ghost(now):Ghost<[u8;8]>, Ghost(slots):Ghost<Map<u8,Phase>>,
)->(out:Result<Option<u8>,u8>)
    requires live_word(old(perm).value(),now,slots), seen<128,
        old(perm).id()==cell.id(),
    ensures final(perm).id()==cell.id(),
        match out {
            Err(actual) => actual==old(perm).value() && actual!=seen
                && final(perm).value()==actual,
            Ok(None) => seen==0 && final(perm).value()==old(perm).value(),
            Ok(Some(id)) => seen!=0 && seen==old(perm).value() && id<7 && slots[id]==Phase::Free
                && id==choose_slot(seen).0 && final(perm).value()==choose_slot(seen).1
                && live_word(final(perm).value(),now,slots.insert(id,Phase::Reserved)),
        },
{
    if let Some((id,remaining))=reserve_mask(seen) {
        match cell.compare_exchange(Tracked(perm),seen,remaining) {
            Ok(_) => {
                let _ = reserve_cut(seen,Ghost(plain(now)),Ghost(slots));
                Ok(Some(id))
            }
            Err(actual) => Err(actual),
        }
    } else {
        Ok(None)
    }
}

// Returned means the exclusive owner has already cleared the cell. The
// mask RMW restores exactly one capacity credit without losing peers.
fn release_slot(
    cell:&PAtomicU8, Tracked(perm):Tracked<&mut PermissionU8>, id:u8,
    Ghost(now):Ghost<[u8;8]>, Ghost(slots):Ghost<Map<u8,Phase>>,
)
    requires live_word(old(perm).value(),now,slots), id<7,
        slots[id]==Phase::Returned, old(perm).id()==cell.id(),
    ensures final(perm).id()==cell.id(),
        live_word(final(perm).value(),now,slots.insert(id,Phase::Free)),
        final(perm).value()==old(perm).value() | (1u8 << id),
{
    let previous=cell.fetch_or(Tracked(perm),released(id));
    let _=return_cut(previous,id,Ghost(plain(now)),Ghost(slots));
}
}

verus! {
spec fn matched_oldest(b:[u8;8],after:[u8;8],id:u8)->bool {
    &&& closed(after)==closed(b)
    &&& exists|i:usize| #[trigger] oldest_chosen(b,i) && b[i as int]==id
        && contents(after)==contents(b).remove(i as int)
}

fn oldest_attempt(
    cell:&PAtomicU64, Tracked(perm):Tracked<&mut PermissionU64>,
    seen:[u8;8], Ghost(now):Ghost<[u8;8]>,
    Ghost(bits):Ghost<u8>, Ghost(slots):Ghost<Map<u8,Phase>>,
)->(out:Result<Option<u8>,u64>)
    requires valid(seen), live_word(bits,now,slots),
        old(perm).id()==cell.id(),old(perm).value()==encoded(now),
    ensures final(perm).id()==cell.id(),
        match out {
            Err(actual)=>actual==encoded(now) && actual!=encoded(seen)
                && final(perm).value()==actual,
            Ok(None)=>final(perm).value()==encoded(now) && blocked(seen),
            Ok(Some(id))=>seen==now && id<7 && slots[id]==Phase::Published
                && exists|after:[u8;8]| #[trigger] encoded(after)==final(perm).value()
                    && live_word(bits,after,slots.insert(id,Phase::Claimed))
                    && matched_oldest(now,after,id) && len(after)+1==len(now),
        },
{
    let (after,result,next)=oldest_equivalent(seen);
    let current=u64_from_le_bytes(&seen);
    proof {
        if current==next {injective(seen,after);}
        if result.is_some() {
            let i=choose|i:usize| #[trigger] oldest_chosen(seen,i)
                && result==Some(seen[i as int])
                && contents(after)==contents(seen).remove(i as int);
            contents(seen).remove_ensures(i as int);
            if current==encoded(now) {
                injective(seen,now);
                remove_index(bits,now,slots,after,i as int);
                assert(raw_id(seen[i as int])==result.unwrap());
            }
            assert(len(after)+1==len(seen));
            assert(current!=next);
        }
    }
    let permission=Tracked(perm);
    let outcome=index_attempt!(current,next,result,cell.compare_exchange(permission,current,next));
    proof {
        if let Ok(Some(id))=outcome {
            assert(encoded(after)==perm.value());
            assert(live_word(bits,after,slots.insert(id,Phase::Claimed)));
            assert(matched_oldest(now,after,id));
        }
    }
    outcome
}
}

// Both boxed and inline owner drains remove exactly the oldest ID.
verus! {
proof fn head_tail(b:[u8;8],after:[u8;8],id:u8)
    requires valid(b),valid(after),matched(b,after,id,false),len(after)+1==len(b),
    ensures ids(b)==seq![id]+ids(after),
{
    projection(b);
    projection(after);
    contents(b).remove_ensures(0);
    assert(ids(b)[0]==id);
    assert forall|j:int| 0<=j<len(after) implies #[trigger] ids(after)[j]==ids(b)[j+1] by {
        assert(contents(after)[j]==contents(b)[j+1]);
    }
    assert(ids(b) =~= seq![id]+ids(after));
}
}
