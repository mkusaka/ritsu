// Share the actual intrusive writes and payload moves with the verifier.
macro_rules! admission_links {
    ($emit:ident) => {
        $emit! {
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
                /// Append a job. Only movable jobs can be stolen.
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
                pub fn pop_front(&mut self) -> Option<T> {
                    self.unlink(self.head)
                }
                /// Remove the newest movable job while preserving all other jobs in order.
                pub fn steal(&mut self) -> Option<T> {
                    self.unlink(self.newest)
                }
            }
        }
    };
}
