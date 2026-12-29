#[cfg_attr(verus_only, verus_verify)]
struct Link<T> {
    value: Option<T>,
    previous: usize,
    next: usize,
    previous_movable: usize,
    movable: bool,
}

/// Intrusive indices into a single owner-local vector. The caller holds
/// the same reservation lock for the classification and the removal.
/// `push_back` appends an item and marks whether it may be stolen,
/// `pop_front` removes the oldest item of either kind, and `steal`
/// removes the newest movable one.
#[cfg_attr(verus_only, verus_verify)]
pub struct AdmissionDeque<T> {
    cells: Vec<Link<T>>,
    head: usize,
    tail: usize,
    newest: usize,
    free: usize,
    movable: usize,
    len: usize,
}

impl<T> AdmissionDeque<T> {
    /// Create an empty deque with room for this many items before it grows.
    pub fn with_capacity(capacity: usize) -> Self {
        reserved_links(capacity)
    }
}

impl<T> AdmissionDeque<T> {
    /// Number of stored items, movable or not.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.stored()))]
    pub fn len(&self) -> usize {
        self.len
    }
    /// Whether the deque stores nothing.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == (self.stored() == 0)))]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl<T> AdmissionDeque<T> {
    /// Append a job. Only movable jobs can be stolen.
    #[cfg_attr(verus_only, verus_spec(
        requires can_push(old(self)),
        ensures appended(old(self), final(self), value, movable),
    ))]
    pub fn push_back(&mut self, value: T, movable: bool) {
        let link = Link {
            value: Some(value),
            previous: self.tail,
            next: END,
            previous_movable: self.newest,
            movable,
        };
        let id = if self.free == END {
            self.cells.push(link);
            self.cells.len() - 1
        } else {
            let id = self.free;
            self.free = self.cells[id].next;
            self.cells[id] = link;
            id
        };
        if self.tail == END {
            self.head = id;
        } else {
            self.cells[self.tail].next = id;
        }
        self.tail = id;
        self.len += 1;
        if movable {
            self.newest = id;
            self.movable += 1;
        }
    }
}

impl<T> AdmissionDeque<T> {
    #[cfg_attr(verus_only, verus_spec(out =>
        requires can_unlink(old(self), id),
        ensures detached(old(self), final(self), id, out),
    ))]
    fn unlink(&mut self, id: usize) -> Option<T> {
        if id == END {
            return None;
        }
        let link = &mut self.cells[id];
        let value = remove(&mut link.value);
        let (left, right) = (link.previous, link.next);
        if link.movable {
            self.movable -= 1;
            // Removing the oldest movable leaves an obsolete backward
            // edge at the bottom. Never follow it once the count is zero.
            self.newest = after_removal(self.movable, self.newest, id, link.previous_movable);
        }
        link.next = self.free;
        self.free = id;
        if left == END {
            self.head = right;
        } else {
            self.cells[left].next = right;
        }
        if right == END {
            self.tail = left;
        } else {
            self.cells[right].previous = left;
        }
        self.len -= 1;
        value
    }
    /// Remove the oldest job, including pinned jobs.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires can_unlink(old(self), old(self).oldest_id()),
        ensures detached(old(self), final(self), old(self).oldest_id(), out),
    ))]
    pub fn pop_front(&mut self) -> Option<T> {
        self.unlink(self.head)
    }
    /// Remove the newest movable job while preserving all other jobs in order.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires can_unlink(old(self), old(self).mobile_id()),
        ensures detached(old(self), final(self), old(self).mobile_id(), out),
    ))]
    pub fn steal(&mut self) -> Option<T> {
        self.unlink(self.newest)
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.cells.len() == 0, out.head == END, out.tail == END, out.newest == END,
        out.free == END, out.movable == 0, out.len == 0,
))]
fn reserved_links<T>(capacity: usize) -> AdmissionDeque<T> {
    AdmissionDeque {
        cells: Vec::with_capacity(capacity),
        head: END,
        tail: END,
        newest: END,
        free: END,
        movable: 0,
        len: 0,
    }
}
