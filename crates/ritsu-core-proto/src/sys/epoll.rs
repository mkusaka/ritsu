//! Edge-triggered epoll.
use super::{alarm::Alarm, Event};
use rustix::{
    buffer::spare_capacity,
    event::{
        epoll::{self, EventData, EventFlags},
        eventfd, EventfdFlags, Timespec,
    },
    time::{
        timerfd_create, timerfd_settime, Itimerspec, TimerfdClockId, TimerfdFlags,
        TimerfdTimerFlags,
    },
};
use std::{
    io,
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

const NOTIFY: u64 = u64::MAX;
pub struct Queue {
    epoll: OwnedFd,
    /// Each write is an edge. Read only on saturation.
    bell: OwnedFd,
    /// Never read. Each time it goes off is an edge. Miri has none, and then waits
    /// have a timeout as on macOS.
    timer: Option<OwnedFd>,
    alarm: Alarm,
}

/// Memory for the raw events of one thread.
pub type Buffer = Vec<epoll::Event>;

impl Queue {
    pub fn new() -> io::Result<Self> {
        let epoll = epoll::create(epoll::CreateFlags::CLOEXEC)?;
        let bell = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
        let flags = EventFlags::IN | EventFlags::ET;
        epoll::add(&epoll, &bell, EventData::new_u64(NOTIFY), flags)?;
        let mut timer = None;
        if !cfg!(miri) {
            let kind = TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK;
            let new = timerfd_create(TimerfdClockId::Monotonic, kind)?;
            epoll::add(&epoll, &new, EventData::new_u64(NOTIFY), flags)?;
            timer = Some(new);
        }
        Ok(Self {
            epoll,
            bell,
            timer,
            alarm: Alarm::default(),
        })
    }

    /// Room for the events that one wait can return.
    pub fn buffer(events: usize) -> Buffer {
        Vec::with_capacity(events)
    }

    /// Report the edges of a source, starting with its present state. The source leaves
    /// the queue when its descriptor is closed.
    pub fn add(&self, source: &impl AsFd, key: u64) -> io::Result<()> {
        let flags =
            EventFlags::IN | EventFlags::OUT | EventFlags::PRI | EventFlags::RDHUP | EventFlags::ET;
        epoll::add(&self.epoll, source, EventData::new_u64(key), flags)?;
        Ok(())
    }

    /// Forget a source whose file can outlive its descriptor. Any error means that it is not
    /// there any more.
    pub fn delete(&self, source: &impl AsFd) {
        let _ = epoll::delete(&self.epoll, source);
    }

    /// End a wait at the time of the first timer, also one that has begun. Returns false if a
    /// wait that has begun does not notice this.
    ///
    /// A timerfd, because epoll_wait counts milliseconds, and epoll_pwait2 may end late by a
    /// thousandth of its length and by 50 us at least. The waiting thread would also have to
    /// wake up to shorten either.
    pub fn set_alarm(&self, first: impl FnOnce() -> Option<Instant>) -> bool {
        let Some(timer) = &self.timer else {
            return false;
        };
        self.alarm
            .update(first, |_, left| go_off_after(timer, left));
        true
    }

    /// Wait for events, a call of `notify`, the first timer or the limit, which is rounded up
    /// to a millisecond. `look` does not wait.
    pub fn wait(
        &self,
        raw: &mut Buffer,
        events: &mut Vec<Event>,
        look: bool,
        first: impl Fn() -> Option<Instant>,
        limit: Option<Instant>,
    ) {
        let limit = if look || self.set_alarm(&first) {
            super::limit(look, limit)
        } else {
            super::limit(look, first().into_iter().chain(limit).min())
        };
        self.fetch(raw, events, limit);
    }

    #[cfg(feature = "own-event-queues")]
    pub fn wait_owned(
        &self,
        raw: &mut Buffer,
        events: &mut Vec<Event>,
        first: Option<Instant>,
        limit: Option<Instant>,
    ) {
        // Only the owner sets its timerfd. A remote minimum interrupts this wait instead.
        let deadline = if first.is_none() || self.set_alarm(|| first) {
            limit
        } else {
            first.into_iter().chain(limit).min()
        };
        self.fetch(raw, events, super::limit(false, deadline));
    }

    #[inline]
    fn fetch(&self, raw: &mut Buffer, events: &mut Vec<Event>, limit: Option<Duration>) {
        let limit = limit.map(|limit| Timespec::try_from(limit).expect("at most a day"));
        raw.clear();
        super::waited(epoll::wait(
            &self.epoll,
            spare_capacity(raw),
            limit.as_ref(),
        ));
        events.extend(raw.iter().filter_map(translate));
    }

    /// Make one present or future `wait` return.
    pub fn notify(&self) {
        use rustix::io::{read, write, Errno};
        loop {
            match write(&self.bell, &1u64.to_ne_bytes()) {
                Ok(_) => return,
                Err(Errno::INTR) => continue,
                // The waiter may already have taken the edge that filled the counter.
                Err(Errno::AGAIN) => {
                    let _ = read(&self.bell, &mut [0; 8]);
                }
                Err(error) => panic!("cannot signal an eventfd: {error}"),
            }
        }
    }
}

#[cfg(all(test, not(miri)))]
#[test]
fn notify_after_consuming_the_last_counter_edge() {
    let queue = Queue::new().unwrap();
    rustix::io::write(&queue.bell, &(u64::MAX - 1).to_ne_bytes()).unwrap();
    let mut raw = Queue::buffer(1);
    queue.wait(&mut raw, &mut Vec::new(), true, || None, None);
    assert_eq!(raw.len(), 1);
    queue.notify();
    queue.wait(&mut raw, &mut Vec::new(), true, || None, None);
    assert_eq!(raw.len(), 1);
}

#[cfg(all(test, not(miri), feature = "own-event-queues"))]
#[test]
fn owned_wait_arms_a_timer_after_an_empty_wait() {
    let queue = Queue::new().unwrap();
    let mut raw = Queue::buffer(1);
    let mut events = Vec::new();
    let limit = Instant::now() + Duration::from_secs(1);
    queue.notify();
    queue.wait_owned(&mut raw, &mut events, None, Some(limit));
    assert_eq!(raw.len(), 1);
    queue.wait_owned(&mut raw, &mut events, Some(Instant::now()), Some(limit));
    assert_eq!(raw.len(), 1);
    assert!(events.is_empty());
}

fn go_off_after(timer: &OwnedFd, left: Duration) {
    let value = Itimerspec {
        it_interval: Timespec::default(),
        it_value: Timespec::try_from(left.min(super::DAY)).expect("at most a day"),
    };
    timerfd_settime(timer, TimerfdTimerFlags::empty(), &value)
        .expect("the timer is private and the time is valid");
}

/// None for the bell and the timer.
fn translate(event: &epoll::Event) -> Option<Event> {
    let (key, flags) = (event.data.u64(), event.flags);
    let ended = flags.intersects(EventFlags::RDHUP | EventFlags::HUP | EventFlags::ERR);
    let failed = flags.intersects(EventFlags::HUP | EventFlags::ERR);
    (key != NOTIFY).then_some(Event {
        key,
        readable: ended || flags.intersects(EventFlags::IN | EventFlags::PRI),
        writable: failed || flags.contains(EventFlags::OUT),
        closed: ended,
        urgent: flags.contains(EventFlags::PRI),
    })
}
