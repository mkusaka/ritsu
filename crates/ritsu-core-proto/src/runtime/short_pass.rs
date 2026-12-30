//! One deferral per movable runnable. The hint never grants a poll right.
use super::{sys, Duration, Header, Instant, Relaxed, Runnable, VecDeque};

pub(crate) struct Sample<'a>(&'a Header, Instant);

fn now() -> Instant {
    #[cfg(all(test, not(ritsu_model)))]
    if let Some(time) = tests::tick() {
        return time;
    }
    sys::time::now()
}

pub(crate) fn start(header: &dyn std::any::Any) -> Option<Sample<'_>> {
    let header = header.downcast_ref::<Header>()?;
    (!header.pinned).then(|| Sample(header, now()))
}

impl Sample<'_> {
    pub(crate) fn pending(self) {
        let elapsed = now().saturating_duration_since(self.1);
        self.0
            .slow
            .store(elapsed >= Duration::from_micros(100), Relaxed);
    }
}

/// Called under the queue lock just after popping a movable FIFO head.
/// Its old slot pays for the append; no allocation or extra publication.
pub(super) fn select(
    head: Runnable<Header>,
    rest: &mut VecDeque<Runnable<Header>>,
) -> Runnable<Header> {
    if head.header().slow.load(Relaxed)
        && rest
            .front()
            .is_some_and(|next| !next.header().slow.load(Relaxed))
    {
        head.header().slow.store(false, Relaxed);
        rest.push_back(head);
        return rest.pop_front().expect("just appended");
    }
    head
}

#[cfg(all(test, not(ritsu_model)))]
mod tests {
    use super::*;
    use crate::runtime::{Builder, Spawner};
    use std::{cell::Cell, future::poll_fn, sync::mpsc, task::Poll};

    // Only the hint clock is synthetic. Keep the runtime's deadlines real.
    thread_local! {
        static CLOCK: Cell<Option<Instant>> = const { Cell::new(None) };
        static READS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn tick() -> Option<Instant> {
        let time = CLOCK.get()?;
        READS.set(READS.get() + 1);
        Some(time)
    }

    // One worker; each row is one instance of the same future type. A final
    // uncharged poll reports completion. All tasks start before any can resume.
    fn order(rows: Vec<Vec<u64>>) -> (Vec<usize>, usize) {
        let runtime = Builder::new(1).build().unwrap();
        let (send, recv) = mpsc::channel();
        let total = rows.iter().map(|row| row.len() + 1).sum::<usize>();
        runtime
            .spawn(async move {
                let spawner = Spawner::current().unwrap();
                CLOCK.set(Some(Instant::now()));
                for (id, row) in rows.into_iter().enumerate() {
                    let send = send.clone();
                    let mut turns = row.into_iter();
                    spawner
                        .spawn(poll_fn(move |cx| {
                            send.send((id, READS.get())).unwrap();
                            if let Some(us) = turns.next() {
                                CLOCK.set(Some(CLOCK.get().unwrap() + Duration::from_micros(us)));
                                cx.waker().wake_by_ref();
                                Poll::Pending
                            } else {
                                Poll::Ready(())
                            }
                        }))
                        .detach();
                }
            })
            .detach();
        let limit = Duration::from_secs(10);
        let events: Vec<_> = (0..total)
            .map(|_| recv.recv_timeout(limit).unwrap())
            .collect();
        runtime.shutdown(limit).unwrap();
        (
            events.iter().map(|e| e.0).collect(),
            events.last().unwrap().1,
        )
    }

    #[test]
    fn five_microseconds_passes_a_repeating_long_poll() {
        let (ids, _) = order(vec![vec![200, 200], vec![5, 5]]);
        assert_eq!(&ids[..4], [0, 1, 1, 0]);
    }

    #[test]
    fn short_neighbour_passes_once_even_if_the_prediction_is_wrong() {
        // The next turn reverses the costs. A stale mark must not survive it.
        let (ids, _) = order(vec![vec![100, 5], vec![99, 20_000]]);
        assert_eq!(ids, [0, 1, 1, 0, 0, 1]);
    }

    #[test]
    fn either_class_makes_progress_against_a_stream() {
        for (one, many) in [(200, 5), (5, 200)] {
            let mut rows = vec![vec![many; 64]; 15];
            rows.insert(0, vec![one; 64]);
            let (ids, _) = order(rows);
            for id in 0..16 {
                let positions: Vec<_> = (0..ids.len()).filter(|&i| ids[i] == id).collect();
                assert_eq!(positions.len(), 65);
                assert!(positions.windows(2).all(|w| w[1] - w[0] <= 32));
            }
        }
    }

    #[test]
    fn equal_turns_keep_fifo_and_pay_two_clock_reads_per_pending() {
        for us in [5, 200] {
            let (ids, reads) = order(vec![vec![us; 100]; 10]);
            assert!(ids.into_iter().eq((0..10).cycle().take(1010)));
            assert_eq!(reads, 2010);
            println!("{us} us: 1000 pending + 10 ready, {reads} hint clock reads, FIFO");
        }
    }
}
