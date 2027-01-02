use super::bounds::accumulate;
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
// Little-endian base 128 after the saturated prefix. Width includes the terminator.
pub open spec fn digits(w: Seq<u8>, room: nat) -> Option<(nat, nat)>
    decreases room,
{
    if room == 0 || w.len() == 0 { None }
    else if w[0] < 128 { Some((w[0] as nat, 1)) }
    else {
        match digits(w.skip(1), (room-1) as nat) {
            None => None,
            Some((n, k)) => Some(((w[0]-128) as nat + 128*n, k+1)),
        }
    }
}

pub open spec fn read(w: Seq<u8>, tag: u8, mask: u8) -> Option<(nat, nat)> {
    if w.len() == 0 || w[0] < tag || w[0] > tag + mask { None }
    else if w[0] < tag + mask { Some(((w[0]-tag) as nat, 1)) }
    else {
        match digits(w.skip(1), 9) {
            None => None,
            Some((n, k)) => Some((mask as nat + n, k+1)),
        }
    }
}

pub open spec fn exact(r: Option<(usize, usize)>, v: Option<(nat, nat)>, len: nat, max: nat) -> bool {
    match r {
        Some((n, k)) => v == Some((n as nat, k as nat)) && 1 <= k <= len && k <= max,
        None => v.is_none() || v.unwrap().0 > usize::MAX,
    }
}

pub open spec fn prefix(tag: u8, mask: u8, n: nat) -> Seq<u8> {
    if n < mask { seq![(tag+n) as u8] }
    else if n < mask + 128 { seq![(tag+mask) as u8, (n-mask) as u8] }
    else { seq![(tag+mask) as u8, (128+(n-mask)%128) as u8, ((n-mask)/128) as u8] }
}
}

// At most nine digits. Fold the high part first so the HPACK checked
// multiply/add step needs only the fixed radix, never a host-sized shift.
#[cfg_attr(verus_only, verus_spec(r =>
    requires room <= 9,
    ensures exact(r, digits(w@, room as nat), w.len() as nat, room as nat),
    decreases room,
))]
fn tail(w: &[u8], room: usize) -> Option<(usize, usize)> {
    if w.is_empty() || room == 0 {
        return None;
    }
    let b = w[0];
    if b < 128 {
        return Some((b as usize, 1));
    }
    let (n, k) = tail(&w[1..], room - 1)?;
    let total = accumulate((b - 128) as usize, n as u64, 128)?;
    Some((total, k + 1))
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires tag + mask <= 255,
    ensures exact(r, read(w@, tag, mask), w.len() as nat, 10),
))]
pub(super) fn number(w: &[u8], tag: u8, mask: u8) -> Option<(usize, usize)> {
    if w.is_empty() || w[0] < tag || w[0] > tag + mask {
        return None;
    }
    if w[0] < tag + mask {
        return Some(((w[0] - tag) as usize, 1));
    }
    let (n, k) = tail(&w[1..], 9)?;
    Some((n.checked_add(mask as usize)?, k + 1))
}

// The largest literal length is 8192, so two continuation digits suffice.
#[cfg_attr(verus_only, verus_spec(
    requires tag + mask <= 255, n <= 8192, old(out).len() <= 65536,
    ensures final(out)@ == old(out)@ + prefix(tag, mask, n as nat),
        final(out).len() <= old(out).len() + 3,
))]
pub(super) fn emit(out: &mut Vec<u8>, tag: u8, mask: u8, n: usize) {
    if n < mask as usize {
        out.push(tag + n as u8);
    } else {
        out.push(tag + mask);
        let rest = n - mask as usize;
        if rest < 128 {
            out.push(rest as u8);
        } else {
            out.push(128 + (rest % 128) as u8);
            out.push((rest / 128) as u8);
        }
    }
    #[cfg(verus_only)]
    proof! { assert(out@ =~= old(out)@ + prefix(tag, mask, n as nat)); }
}
