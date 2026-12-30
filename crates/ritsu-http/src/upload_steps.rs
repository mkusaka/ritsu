//! The offered suffix and the only successful transition of the upload cursor.
use std::{collections::VecDeque, sync::Arc};
#[cfg(verus_only)]
use vstd::prelude::*;

/// Small bodies share a write with their head.
#[cfg_attr(verus_only, verus_verify)]
pub(super) const COALESCE: usize = 8 * 1024;

#[cfg_attr(verus_only, verus_spec(
    requires old(queue)@.len() == 0,
    ensures final(queue)@.len() > 0,
        match body {
            Some(b) if b.len() <= COALESCE => final(queue)@.len() == 1 && final(queue)@[0]@ == head@ + b@,
            Some(b) => final(queue)@.len() == 2 && final(queue)@[0]@ == head@ && final(queue)@[1] == b,
            None => final(queue)@.len() == 1 && final(queue)@[0]@ == head@,
        },
))]
pub(super) fn start(
    queue: &mut VecDeque<Arc<Vec<u8>>>,
    mut head: Vec<u8>,
    body: Option<Arc<Vec<u8>>>,
) {
    let rest = match body {
        Some(bytes) if bytes.len() <= COALESCE => {
            head.extend_from_slice(&bytes);
            None
        }
        other => other,
    };
    queue.push_back(Arc::new(head));
    if let Some(bytes) = rest {
        queue.push_back(bytes);
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out.is_some() == (queue@.len() > 0), out.is_some() ==> out.unwrap() == queue@[0],
))]
pub(super) fn front(queue: &VecDeque<Arc<Vec<u8>>>) -> Option<Arc<Vec<u8>>> {
    match queue.len() {
        0 => None,
        _ => Some(queue[0].clone()),
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires sent <= piece.len(),
    ensures out@ == piece@.skip(sent as int),
))]
pub(super) fn offer(piece: &[u8], sent: usize) -> &[u8] {
    &piece[sent..]
}

#[cfg_attr(verus_only, verus_spec(ok =>
    requires if old(queue)@.len() == 0 { *old(sent) == 0 } else { *old(sent) < old(queue)@[0].len() },
    ensures ok == (old(queue)@.len() > 0 && 0 < count <= old(queue)@[0].len() - *old(sent)),
        !ok ==> final(queue)@ == old(queue)@ && *final(sent) == *old(sent),
        ok ==> if *old(sent) + count == old(queue)@[0].len() {
            final(queue)@ == old(queue)@.skip(1) && *final(sent) == 0
        } else {
            final(queue)@ == old(queue)@ && *final(sent) == *old(sent) + count
        },
))]
pub(super) fn accept(queue: &mut VecDeque<Arc<Vec<u8>>>, sent: &mut usize, count: usize) -> bool {
    let front = match queue.len() {
        0 => return false,
        _ => queue[0].len(),
    };
    if count == 0 || count > front - *sent {
        return false;
    }
    *sent += count;
    if *sent == front {
        queue.pop_front();
        *sent = 0;
    }
    true
}
