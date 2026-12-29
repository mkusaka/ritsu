//! Shared std contracts missing from the pinned vstd. See docs/tcb.md.
//! Import with `#[path]` from a root with `#![feature(allocator_ext)]`.
use std::alloc::{Allocator, AllocatorClone};
use std::collections::{BTreeMap, VecDeque, btree_map::OccupiedEntry, vec_deque};
use std::ops::{Deref, DerefMut, RangeBounds};
use std::sync::{Mutex, MutexGuard, PoisonError};
use vstd::prelude::*;
use vstd::std_specs::btree::btree_map_wf;
use vstd::std_specs::cmp::OrdSpec;
use vstd::std_specs::iter::IteratorSpec;
use vstd::std_specs::range::{slice_range_start, slice_range_end, slice_range_valid};
use vstd::laws_cmp::obeys_cmp;

verus! {
// Checked conversion: valid_up_to is the longest complete prefix. A missing
// error length means the remaining bytes can still become one scalar.
#[verifier::external_type_specification]
#[verifier::external_body]
pub struct ExUtf8Error(std::str::Utf8Error);

pub uninterp spec fn good(e: std::str::Utf8Error) -> usize;
pub uninterp spec fn broken(e: std::str::Utf8Error) -> bool;

pub open spec fn repairable(b: Seq<u8>) -> bool {
    exists|suffix: Seq<u8>| #[trigger] vstd::utf8::valid_utf8(b + suffix)
}

pub assume_specification[std::str::from_utf8](b: &[u8]) -> (r: Result<&str, std::str::Utf8Error>)
    ensures
        r.is_ok() == vstd::utf8::valid_utf8(b@),
        r.is_ok() ==> vstd::utf8::encode_utf8(r.unwrap()@) == b@,
        r.is_err() ==> ({
            let e = r.unwrap_err();
            let n = good(e) as int;
            &&& 0 <= n < b.len()
            &&& vstd::utf8::valid_utf8(b@.take(n))
            &&& forall|j: int| n < j <= b.len() ==> !vstd::utf8::valid_utf8(#[trigger] b@.take(j))
            &&& broken(e) == !repairable(b@)
            &&& !broken(e) ==> b.len() - n <= 3
        });

pub assume_specification[std::str::Utf8Error::valid_up_to](e: &std::str::Utf8Error) -> (n: usize)
    ensures n == good(*e);
pub assume_specification[std::str::Utf8Error::error_len](e: &std::str::Utf8Error) -> (n: Option<usize>)
    ensures n.is_some() == broken(*e);

#[verifier::external_type_specification]
#[verifier::external_body]
#[verifier::reject_recursive_types(T)]
#[verifier::reject_recursive_types(A)]
pub struct ExDrain<'a,T:'a,A:Allocator>(vec_deque::Drain<'a,T,A>);

#[verifier::external_type_specification]
#[verifier::external_body]
#[verifier::reject_recursive_types(T)]
#[verifier::reject_recursive_types(A)]
pub struct ExVecDrain<'a,T:'a,A:Allocator>(std::vec::Drain<'a,T,A>);

// VecDeque::drain: “Removes the specified range from the deque in bulk, returning all
// removed elements as an iterator. If the iterator is dropped before
// being fully consumed, it drops the remaining removed elements.”
// Normal consumption/drop only: leaking a Drain is outside this contract.
pub assume_specification<'a,T,A:Allocator,R:RangeBounds<usize>>[VecDeque::<T,A>::drain::<R>](
    q: &'a mut VecDeque<T,A>, range:R) -> (it:vec_deque::Drain<'a,T,A>)
    requires slice_range_valid(&range, old(q)@.len()),
    ensures it.obeys_prophetic_iter_laws(), it.decrease() is Some, (
        it.remaining() == old(q)@.subrange(slice_range_start(&range),slice_range_end(&range,old(q)@.len()))
        && final(q)@ == old(q)@.take(slice_range_start(&range)) + old(q)@.skip(slice_range_end(&range,old(q)@.len()))
    );

// Vec::drain: “Removes the subslice indicated by the given range from the vector,
// returning a double-ended iterator over the removed subslice.”
pub assume_specification<'a,T,A:Allocator+std::alloc::AllocatorNightly,R:RangeBounds<usize>>[Vec::<T,A>::drain::<R>](
    q: &'a mut Vec<T,A>, range:R) -> (it:std::vec::Drain<'a,T,A>)
    requires slice_range_valid(&range, old(q)@.len()),
    ensures it.obeys_prophetic_iter_laws(), (
        it.remaining() == old(q)@.subrange(slice_range_start(&range),slice_range_end(&range,old(q)@.len()))
        && final(q)@ == old(q)@.take(slice_range_start(&range)) + old(q)@.skip(slice_range_end(&range,old(q)@.len()))
    );

// Extend::extend: “Extend a collection with the contents of an iterator.”
pub assume_specification<T,A:Allocator,I:IntoIterator<Item=T>>[<VecDeque<T,A> as Extend<T>>::extend::<I>](
    q:&mut VecDeque<T,A>, input:I)
    ensures exists|it:I::IntoIter| #[trigger] (I::into_iter).ensures((input,),it)
        && (it.obeys_prophetic_iter_laws() ==> final(q)@ == old(q)@ + it.remaining());

pub assume_specification<T,A:Allocator,I:IntoIterator<Item=T>>[<Vec<T,A> as Extend<T>>::extend::<I>](
    q:&mut Vec<T,A>, input:I)
    ensures exists|it:I::IntoIter| #[trigger] (I::into_iter).ensures((input,),it)
        && (it.obeys_prophetic_iter_laws() ==> final(q)@ == old(q)@ + it.remaining());

#[verifier::external_type_specification]
#[verifier::external_body]
#[verifier::reject_recursive_types(K)]
#[verifier::reject_recursive_types(V)]
#[verifier::reject_recursive_types(A)]
pub struct ExOccupied<'a,K,V,A:AllocatorClone>(OccupiedEntry<'a,K,V,A>);

pub uninterp spec fn pair<K,V,A:AllocatorClone>(e:OccupiedEntry<K,V,A>) -> (K,V);
#[verifier::prophetic]
pub uninterp spec fn removed<K,V,A:AllocatorClone>(e:OccupiedEntry<K,V,A>) -> bool;

// BTreeMap::first_entry: “Returns the first entry in the map for in-place manipulation.
// The key of this entry is the minimum key in the map.”
pub assume_specification<'a,K:Ord,V,A:AllocatorClone>[BTreeMap::<K,V,A>::first_entry](
    m:&'a mut BTreeMap<K,V,A>) -> (o:Option<OccupiedEntry<'a,K,V,A>>)
    requires btree_map_wf(old(m)), obeys_cmp::<K>(),
    ensures btree_map_wf(final(m)), match o {
        None => old(m)@.dom().is_empty() && final(m)@ == old(m)@,
        Some(e) => {
            let k = pair(e).0;
            &&& old(m)@.contains_key(k)
            &&& old(m)@[k] == pair(e).1
            &&& forall|i:K| #[trigger] old(m)@.contains_key(i) ==> k.cmp_spec(&i) != std::cmp::Ordering::Greater
            &&& final(m)@ == if removed(e) { old(m)@.remove(k) } else { old(m)@ }
        }
    };

// OccupiedEntry::get: “Gets a reference to the value in the entry.”
pub assume_specification<'a,'b,K:Ord,V,A:AllocatorClone>[OccupiedEntry::get](
    e:&'b OccupiedEntry<'a,K,V,A>) -> (v:&'b V) ensures *v == pair(*e).1;

// OccupiedEntry::remove_entry: “Take ownership of the key and value from the map.”
pub assume_specification<'a,K:Ord,V,A:AllocatorClone>[OccupiedEntry::remove_entry](
    e:OccupiedEntry<'a,K,V,A>) -> (kv:(K,V)) ensures kv == pair(e), removed(e);

// A resolved, unconsumed entry leaves its binding alone, as in vstd's HashMap.
pub broadcast axiom fn entry_kept<K,V,A:AllocatorClone>(e:OccupiedEntry<K,V,A>)
    ensures #[trigger] has_resolved(e) ==> !removed(e);

#[verifier::external_type_specification]
#[verifier::external_body]
#[verifier::reject_recursive_types(T)]
pub struct ExMutex<T:?Sized>(Mutex<T>);
#[verifier::external_type_specification]
#[verifier::external_body]
#[verifier::reject_recursive_types(T)]
pub struct ExGuard<'a,T:?Sized+'a>(MutexGuard<'a,T>);
#[verifier::external_type_specification]
#[verifier::external_body]
#[verifier::reject_recursive_types(T)]
pub struct ExPoison<T>(PoisonError<T>);

pub uninterp spec fn guarded<'b,T:?Sized>(g:&'b MutexGuard<T>) -> &'b T;
pub uninterp spec fn protects<T:?Sized>(m:&Mutex<T>, value:&T) -> bool;

// Mutex::lock: “Acquires a mutex, blocking the current thread until it is able to do so.”
// “Upon returning, the thread is the only thread with the lock held. An RAII guard is returned
// to allow scoped unlock of the lock. When the guard goes out of scope, the mutex will be unlocked.”
// Only successful locks;
// clients must establish protects at initialization and restore it before release.
pub assume_specification<'a,T:?Sized>[Mutex::<T>::lock](m:&'a Mutex<T>)
    -> (r:Result<MutexGuard<'a,T>,PoisonError<MutexGuard<'a,T>>>)
    ensures r is Ok ==> protects(m,guarded(&r->Ok_0));

// MutexGuard: “The data protected by the mutex can be accessed through this guard via
// its Deref and DerefMut implementations.”
pub assume_specification<'a,'b,T:?Sized>[<MutexGuard<'a,T> as Deref>::deref](
    g:&'b MutexGuard<'a,T>) -> (v:&'b T) ensures v == guarded(g);
pub assume_specification<'a,'b,T:?Sized>[<MutexGuard<'a,T> as DerefMut>::deref_mut](
    g:&'b mut MutexGuard<'a,T>) -> (v:&'b mut T)
    ensures &*v == guarded(old(g)), &*final(v) == guarded(final(g));
}
