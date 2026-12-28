// The bytes of all parts, or None if they do not fit. IoSlice and IoSliceMut
// encode each segment length in 32 bits on Windows.
// The proof root supplies `valid_parts` and `requested_bytes`.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_some() == valid_parts(parts@, parts@.len(), cap),
        out.is_some() ==> out.unwrap() == requested_bytes(parts@, parts@.len()),
))]
fn vector_extent(parts: &[Vec<u8>], cap: usize) -> Option<usize> {
    let mut i = 0usize;
    let mut total = Some(0usize);
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= parts.len(),
            total.is_some() == valid_parts(parts@, i as nat, cap),
            total.is_some() ==> total.unwrap() == requested_bytes(parts@, i as nat),
        decreases parts.len() - i,
    ))]
    while i < parts.len() {
        #[cfg(verus_only)]
        proof! {
            let k = i as nat;
            assert(requested_bytes(parts@, k + 1) == requested_bytes(parts@, k) + parts@[k as int].len());
            assert(valid_parts(parts@, k + 1, cap) == (valid_parts(parts@, k, cap)
                && parts@[k as int].len() <= cap && requested_bytes(parts@, k + 1) <= usize::MAX)) by {
                if valid_parts(parts@, k, cap) && parts@[k as int].len() <= cap {
                    assert forall|j: int| 0 <= j < k + 1 implies (#[trigger] parts@[j]).len() <= cap by {
                        if j >= k { assert(j == k); }
                    }
                }
            }
        }
        let n = parts[i].len();
        if let Some(prev) = total {
            total = if n > cap || n > usize::MAX - prev {
                None
            } else {
                Some(prev + n)
            };
        }
        i += 1;
    }
    total
}
