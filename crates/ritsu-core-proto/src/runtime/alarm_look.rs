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
    event_waiting: bool,
}

impl<T: Copy + Ord> AlarmLook<T> {
    pub(super) fn new() -> Self {
        Self {
            next: None,
            due: None,
            event_waiting: false,
        }
    }

    pub(super) fn begin_event_wait(&mut self) {
        debug_assert!(!self.event_waiting);
        self.event_waiting = true;
        self.due = None;
    }

    pub(super) fn end_event_wait(&mut self) {
        debug_assert!(self.event_waiting);
        self.event_waiting = false;
    }

    pub(super) fn event_waiting(&self) -> bool {
        self.event_waiting
    }

    pub(super) fn covers(&self, due: T) -> bool {
        // A remembered minimum can outlive its timer while a callback blocks.
        self.event_waiting || (self.next.is_some() && self.due.is_some_and(|old| old <= due))
    }

    /// Remember an uncovered alarm even if the lookout has not entered a timed wait.
    pub(super) fn cover(&mut self, due: T) -> bool {
        debug_assert!(!self.event_waiting);
        self.due = Some(self.due.map_or(due, |old| old.min(due)));
        if self.next.is_some_and(|next| due < next) {
            self.next = Some(due);
            true
        } else {
            false
        }
    }

    /// Publish the earliest deadline before atomically releasing the park gate.
    pub(super) fn wait_until(&mut self, regular: T) -> T {
        let next = self.due.map_or(regular, |due| due.min(regular));
        self.next = Some(next);
        next
    }

    pub(super) fn enroll(&mut self, due: T) -> Enroll {
        if self.next.is_none() {
            Enroll::Direct
        } else if self.cover(due) {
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

#[cfg(test)]
#[test]
fn only_an_earlier_alarm_shortens_a_published_wait() {
    let mut alarm = AlarmLook::new();
    assert_eq!(alarm.wait_until(20), 20);
    assert_eq!(alarm.enroll(20), Enroll::Waiting);
    assert_eq!(alarm.enroll(21), Enroll::Waiting);
    assert_eq!(alarm.enroll(19), Enroll::Shorten);
    assert!(alarm.covers(19));
    assert!(!alarm.covers(18));
    alarm.leave_wait();
    assert!(!alarm.covers(19));

    alarm.begin_event_wait();
    assert!(alarm.event_waiting());
    assert!(alarm.covers(18));
    alarm.end_event_wait();
    assert!(!alarm.event_waiting());
    assert!(!alarm.covers(18));
}
