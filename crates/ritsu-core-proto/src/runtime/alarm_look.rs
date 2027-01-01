//! A deadline promised by the lookout while it waits. The caller holds its park gate.

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Enroll {
    Direct,
    Waiting,
    Shorten,
}

pub(super) struct AlarmLook<T> {
    next: Option<T>,
    due: Option<T>,
}

impl<T: Copy + Ord> AlarmLook<T> {
    pub(super) fn new() -> Self {
        Self {
            next: None,
            due: None,
        }
    }

    /// Publish the earliest deadline before atomically releasing the park gate.
    pub(super) fn wait_until(&mut self, regular: T) -> T {
        let next = self.due.map_or(regular, |due| due.min(regular));
        self.next = Some(next);
        next
    }

    pub(super) fn enroll(&mut self, due: T) -> Enroll {
        let Some(next) = self.next else {
            return Enroll::Direct;
        };
        self.due = Some(self.due.map_or(due, |old| old.min(due)));
        if due < next {
            self.next = Some(due);
            Enroll::Shorten
        } else {
            Enroll::Waiting
        }
    }

    /// Do not accept new obligations while collecting, resting or calling wakers.
    pub(super) fn leave_wait(&mut self) {
        self.next = None;
    }

    pub(super) fn follow(&mut self, next: Option<T>) {
        self.due = next;
    }

    pub(super) fn pending(&self) -> bool {
        self.due.is_some()
    }

    pub(super) fn take_due(&mut self, now: T) -> bool {
        if self.due.is_some_and(|due| due <= now) {
            self.due = None;
            true
        } else {
            false
        }
    }
}
