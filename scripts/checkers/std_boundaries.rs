//! Finite checks of executable Verus assumptions against the real std.
use std::{
    collections::{BTreeMap, VecDeque},
    net::SocketAddr,
    sync::Mutex,
};

#[kani::proof]
#[kani::unwind(20)]
fn checked_utf8() {
    // A legal two-octet lead and any trailing byte, at both cuts. Compare
    // the first invalid position, incomplete/invalid distinction and bytes.
    let lead = kani::any_where(|b: &u8| (0xc2..=0xdf).contains(b));
    let tail: u8 = kani::any();
    let data = [b'a', lead, tail];
    let cut = kani::any_where(|n: &usize| (2..=3).contains(n));
    match std::str::from_utf8(&data[..cut]) {
        Ok(text) => {
            assert!(cut == 3 && (0x80..=0xbf).contains(&tail));
            assert_eq!(text.as_bytes(), &data[..cut]);
        }
        Err(e) => {
            assert_eq!(e.valid_up_to(), 1, "UTF-8 error starts at the lead octet");
            assert_eq!(e.error_len().is_none(), cut == 2);
            assert!(cut == 2 || !(0x80..=0xbf).contains(&tail));
        }
    }
}

#[kani::proof]
#[kani::unwind(24)]
fn reserve_drain_extend_rotate() {
    // Three symbolic values; one partly consumed drain in each collection,
    // a two-element extension, then all rotations of a two-element deque.
    let [a, b, c]: [u8; 3] = kani::any();
    let mut vector = vec![a, b, c];
    vector.reserve_exact(2);
    let mut d = vector.drain(0..2);
    assert_eq!(d.next(), Some(a));
    drop(d);
    vector.extend([a, b]);
    assert_eq!(vector, [c, a, b]);

    let mut deque = VecDeque::with_capacity(3);
    deque.extend([a, b, c]);
    deque.pop_front();
    deque.push_back(a);
    let mut d = deque.drain(..2);
    assert_eq!(d.next(), Some(b));
    drop(d);
    deque.extend([c]);
    let cut = kani::any_where(|n: &usize| *n <= 2);
    deque.rotate_left(cut);
    assert_eq!(
        deque[0],
        if cut == 1 { c } else { a },
        "deque rotation preserves order"
    );
    assert_eq!(deque[1], if cut == 1 { a } else { c });
}

#[kani::proof]
#[kani::unwind(24)]
fn minimum_binding() {
    // No duplicates, two keys in either insertion order; may keep or remove.
    let [a, b]: [u8; 2] = kani::any();
    let [x, y]: [u8; 2] = kani::any();
    kani::assume(a != b);
    let mut map = BTreeMap::from([(a, x), (b, y)]);
    let entry = map.first_entry().unwrap();
    let (key, value) = if a < b { (a, x) } else { (b, y) };
    assert!(
        *entry.key() == key && *entry.get() == value,
        "first entry is the minimum binding"
    );
    if kani::any() {
        assert_eq!(entry.remove_entry(), (key, value));
        assert_eq!(map.get(&key), None);
    } else {
        assert_eq!(map.get(&key), Some(&value));
    }
}

#[kani::proof]
fn exclusive_guard() {
    // One thread, normal acquisition, no poisoning or blocked progress.
    let before: u32 = kani::any();
    let after: u32 = kani::any();
    let lock = Mutex::new(before);
    let mut guard = lock.lock().unwrap();
    assert_eq!(*guard, before);
    *guard = after;
    drop(guard);
    assert_eq!(*lock.lock().unwrap(), after, "guard writes its own object");
}

#[kani::proof]
#[kani::unwind(12)]
fn string_and_socket() {
    // Two address families with arbitrary ports; one arbitrary ASCII byte
    // and one fixed non-ASCII character. No resolver or native socket.
    let port: u16 = kani::any();
    let v6: bool = kani::any();
    let address: SocketAddr = if v6 {
        ([0u16; 8], port).into()
    } else {
        ([0u8; 4], port).into()
    };
    assert_eq!(address.is_ipv6(), v6, "address family follows variant");
    let capacity = kani::any_where(|n: &usize| *n <= 4);
    let mut text = String::with_capacity(capacity);
    assert!(text.is_empty());
    let byte = kani::any::<u8>() % 128;
    text.push(char::from(byte));
    text.push('Ä');
    let folded = text.to_ascii_lowercase();
    let lower = if (b'A'..=b'Z').contains(&byte) {
        byte + 32
    } else {
        byte
    };
    assert_eq!(
        folded.as_bytes(),
        &[lower, 0xc3, 0x84],
        "only ASCII is folded"
    );
}
