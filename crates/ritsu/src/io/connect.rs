//! Connect to the first address of a list that answers, as RFC 8305 describes it.
use super::connect_steps::{Attempts, Order};
use crate::{
    future::{either, Either, FutureSet},
    time::{now, timeout_at, Timer},
};
use std::{
    future::Future,
    io,
    net::SocketAddr,
    pin::{pin, Pin},
    time::{Duration, Instant},
};

/// How long an attempt runs alone. RFC 8305 recommends it. Shorter ones connect twice where the
/// way is long, and longer ones can be felt.
const DELAY: Duration = Duration::from_millis(250);

pub(super) fn attempt_deadline(duration: Duration) -> io::Result<Instant> {
    if duration.is_zero() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    now()
        .checked_add(duration)
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

async fn attempt<T>(limit: Instant, connect: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    let result = timeout_at(limit, connect).await;
    result.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

async fn indexed<T, F: Future<Output = io::Result<T>>>(
    index: usize,
    limit: Instant,
    socket: Either<Pin<&mut Option<F>>, F>,
) -> (usize, io::Result<T>) {
    let result = match socket {
        Either::Left(mut first) => {
            let result = attempt(limit, first.as_mut().as_pin_mut().unwrap()).await;
            first.set(None);
            result
        }
        Either::Right(next) => attempt(limit, next).await,
    };
    (index, result)
}

/// Everything that still runs is dropped before this returns, and when it is dropped.
pub(super) async fn first_connected<T, F: Future<Output = io::Result<T>>>(
    addresses: &[SocketAddr],
    per_attempt: Duration,
    mut open: impl FnMut(SocketAddr) -> F,
) -> io::Result<T> {
    if addresses.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut attempts = Attempts::new(addresses.len());
    let mut order = Order::new(addresses[0]);
    let mut start = |attempts: &mut Attempts| {
        attempts.start();
        let (index, next) = order.next(addresses).expect("one address per start");
        order = next;
        index
    };
    // The last input may fail before the race even reaches the staggered path.
    let mut last_error = None;
    let mut finish = |attempts: &mut Attempts, index: usize, result: io::Result<T>| {
        let result = result.map_err(|error| {
            if index + 1 == addresses.len() {
                last_error = Some(error);
            }
        });
        attempts
            .finish(result)
            .map(|done| done.map_err(|()| last_error.take().expect("all attempts failed")))
    };
    // Keep the original single timeout on the fast path, even for a long list.
    // Only its deadline changes. A stagger never restarts the socket or its budget.
    let mut first = pin!(None::<F>);
    let (index, limit) = loop {
        crate::coop::checkpoint().await;
        let index = start(&mut attempts);
        let limit = attempt_deadline(per_attempt)?;
        let socket = open(addresses[index]);
        if !attempts.may_start() {
            return finish(&mut attempts, index, attempt(limit, socket).await)
                .expect("last attempt");
        }
        first.set(Some(socket));
        let stagger = limit - per_attempt.saturating_sub(DELAY);
        let result = timeout_at(stagger, first.as_mut().as_pin_mut().unwrap()).await;
        if result.is_err() && stagger < limit {
            break (index, limit);
        }
        first.set(None);
        let result = result.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
        if let Some(done) = finish(&mut attempts, index, result) {
            return done;
        }
    };
    let mut running = FutureSet::new();
    running.push(indexed(index, limit, Either::Left(first)));
    loop {
        crate::coop::checkpoint().await;
        let index = start(&mut attempts);
        let limit = attempt_deadline(per_attempt)?;
        running.push(indexed(index, limit, Either::Right(open(addresses[index]))));
        let next = limit - (per_attempt - DELAY);
        loop {
            // An answer comes before the end of a delay at the same moment.
            let ended = if attempts.may_start() {
                either(running.next(), Timer::at(next)).await
            } else {
                Either::Left(running.next().await)
            };
            let Either::Left(ended) = ended else {
                break;
            };
            let (index, result) = ended.expect("one runs, or the next one has started");
            if let Some(done) = finish(&mut attempts, index, result) {
                return done;
            }
            if attempts.may_start() {
                break;
            }
        }
    }
}

/// The rules in time, on a clock that jumps to the next timer. Nothing here waits.
#[cfg(all(test, feature = "test-clock"))]
mod tests {
    use super::{super::connect_steps::MOST, *};
    use crate::{
        time::{RandomSource, SplitMix64, TestClock},
        LocalExecutor,
    };
    use std::{cell::RefCell, future::pending, rc::Rc};

    const MS: Duration = Duration::from_millis(1);
    /// Long enough for more than [`MOST`] silent addresses.
    const LIMIT: Duration = Duration::from_millis(2600);

    /// What an address does this long after an attempt began.
    #[derive(Clone, Copy, Debug)]
    enum Way {
        Answers(u32),
        Refuses(u32),
        Silent,
    }
    use Way::*;

    #[derive(Default)]
    struct Log {
        began: Vec<Duration>,
        /// When the socket was closed, or handed to the caller.
        ended: Vec<Option<Duration>>,
    }

    struct Socket {
        log: Rc<RefCell<Log>>,
        index: usize,
        clock: TestClock,
        start: Instant,
    }
    impl Drop for Socket {
        fn drop(&mut self) {
            let time = self.clock.now() - self.start;
            self.log.borrow_mut().ended[self.index] = Some(time);
        }
    }

    struct Seen {
        result: Result<usize, io::Error>,
        time: Duration,
        log: Log,
    }

    /// `give_up` drops the whole call at that time.
    fn run(ways: &[Way], give_up: Option<Duration>) -> Seen {
        let clock = TestClock::new();
        let start = clock.now();
        let log = Rc::new(RefCell::new(Log::default()));
        let addresses: Vec<_> = (0..ways.len())
            .map(|index| SocketAddr::from(([127, 0, 0, 1], index as u16)))
            .collect();
        let open = |address: SocketAddr| {
            let index = usize::from(address.port());
            let mut seen = log.borrow_mut();
            // This also says that each is tried once and in order.
            assert_eq!(index, seen.began.len());
            seen.began.push(clock.now() - start);
            seen.ended.push(None);
            let socket = Socket {
                log: log.clone(),
                index,
                clock: clock.clone(),
                start,
            };
            let way = ways[index];
            async move {
                match way {
                    Answers(after) => {
                        Timer::after(after * MS).await;
                    }
                    Refuses(after) => {
                        Timer::after(after * MS).await;
                        return Err(io::ErrorKind::ConnectionRefused.into());
                    }
                    Silent => pending().await,
                }
                Ok(socket)
            }
        };
        let result = clock.run_until(&LocalExecutor::new(), async {
            let end = give_up.map(|time| start + time);
            let result = timeout_at(end, first_connected(&addresses, LIMIT, open)).await;
            let time = clock.now() - start;
            // The winner still exists here.
            let closed = |(index, ended): (usize, &Option<Duration>)| {
                ended.is_some() || matches!(&result, Ok(Ok(socket)) if socket.index == index)
            };
            assert!(
                log.borrow().ended.iter().enumerate().all(closed),
                "a socket is left"
            );
            let result = result.unwrap_or_else(|_| Err(io::ErrorKind::Interrupted.into()));
            (result.map(|socket| socket.index), time)
        });
        assert!(!clock.advance_to_next(), "a timer is left");
        let log = Rc::try_unwrap(log).ok().expect("an attempt is left");
        Seen {
            result: result.0,
            time: result.1,
            log: log.into_inner(),
        }
    }

    /// When an attempt fails, if nothing ends it before.
    fn failure(way: Way, began: Duration) -> Option<Duration> {
        match way {
            Answers(after) if after * MS <= LIMIT => None,
            Refuses(after) if after * MS <= LIMIT => Some(began + after * MS),
            _ => Some(began + LIMIT),
        }
    }

    fn check(ways: &[Way], give_up: Option<Duration>) {
        let seen = run(ways, give_up);
        let began = &seen.log.began;
        let failures: Vec<_> = began
            .iter()
            .zip(ways)
            .map(|(began, way)| failure(*way, *began))
            .collect();
        assert_eq!(began[0], Duration::ZERO);
        for index in 1..ways.len().min(began.len() + 1) {
            let (last, time) = (began[index - 1], began.get(index).copied());
            // The first moment at which it could start, from what those before it do.
            let earlier = || failures[..index].iter().flatten().copied();
            let room = |time| index - earlier().filter(|failed| *failed <= time).count() < MOST;
            let mut moments: Vec<_> = earlier().filter(|time| *time > last).collect();
            moments.push(last + DELAY);
            let mut due = moments.into_iter().filter(|time| room(*time)).min();
            // Failures at the moment of the last start can be the reason for that start. Only its
            // own comes after it for sure.
            let own = failures[index - 1] == Some(last);
            if room(last) && (own || time == Some(last) && earlier().any(|time| time == last)) {
                due = Some(last);
            }
            match time {
                Some(time) => assert_eq!(Some(time), due, "start of {index}"),
                None => assert!(
                    due.is_none_or(|due| due >= seen.time),
                    "{index} never began"
                ),
            }
        }
        let answer = |index: usize| match ways[index] {
            Answers(after) if after * MS <= LIMIT => Some(began[index] + after * MS),
            _ => None,
        };
        let first = (0..began.len()).filter_map(answer).min();
        match seen.result {
            Ok(index) => {
                assert_eq!(answer(index), Some(seen.time));
                assert_eq!(first, Some(seen.time), "another one was first");
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                assert_eq!(Some(seen.time), give_up);
                assert!(first.is_none_or(|first| first >= seen.time));
            }
            Err(error) => {
                assert_eq!(first, None);
                assert_eq!(began.len(), ways.len(), "it gave up too early");
                assert_eq!(failures.iter().flatten().max(), Some(&seen.time));
                let last = match ways[ways.len() - 1] {
                    Refuses(after) if after * MS <= LIMIT => io::ErrorKind::ConnectionRefused,
                    _ => io::ErrorKind::TimedOut,
                };
                assert_eq!(error.kind(), last);
            }
        }
    }

    #[test]
    fn random_lists_follow_the_rules() {
        for seed in 0..2000 {
            let mut random = SplitMix64::new(seed);
            let mut below = |limit: u64| random.next_u64() % limit;
            let ways: Vec<_> = (0..1 + below(14))
                .map(|_| match below(if seed % 2 == 0 { 8 } else { 40 }) {
                    0 => Answers(below(3000) as u32),
                    1 | 2 => Refuses(below(3000) as u32),
                    3 => Refuses(0),
                    _ => Silent,
                })
                .collect();
            let give_up = (below(3) == 0).then(|| below(8000) as u32 * MS);
            println!("seed {seed}: {ways:?}, given up at {give_up:?}");
            check(&ways, give_up);
        }
    }

    #[test]
    fn a_silent_address_costs_one_delay() {
        let time = |ways: &[Way]| run(ways, None).time;
        assert_eq!(time(&[Silent, Answers(5)]), 255 * MS);
        assert_eq!(time(&[Silent, Silent, Answers(5)]), 505 * MS);
        // The next one starts at once after a refusal, also beside a silent one.
        assert_eq!(time(&[Refuses(0), Answers(5)]), 5 * MS);
        assert_eq!(time(&[Silent, Refuses(10), Answers(5)]), 265 * MS);
        // Eight silent ones run until the first is given up after 2600 ms.
        let mut many = [Silent; 10];
        many[9] = Answers(5);
        assert_eq!(time(&many), 2855 * MS);
        // An answer that is only slow can still be the first.
        let slow = run(&[Answers(300), Answers(100)], None);
        assert_eq!((slow.result.unwrap(), slow.time), (0, 300 * MS));
    }

    #[test]
    fn one_delay_for_a_silent_family_can_cost_a_deadline_for_one_broken_server() {
        use std::net::{Ipv4Addr, Ipv6Addr};
        let dial = |prefix: u16, reply: u32, family_down: bool, budget: u32| {
            let mut list: Vec<SocketAddr> = (1..=prefix)
                .map(|port| (Ipv6Addr::LOCALHOST, port).into())
                .collect();
            list.push((Ipv4Addr::LOCALHOST, 1).into());
            let open = |addr: SocketAddr| async move {
                if addr.is_ipv6() && (family_down || addr.port() == 1) {
                    pending::<()>().await;
                }
                let delay = if addr.is_ipv4() { reply } else { 10 };
                Timer::after(delay * MS).await;
                Ok(addr)
            };
            let clock = TestClock::new();
            let start = clock.now();
            let race = first_connected(&list, 5000 * MS, open);
            let result = clock.run_until(&LocalExecutor::new(), async {
                timeout_at(start + budget * MS, race).await
            });
            assert!(!clock.advance_to_next());
            result
                .ok()
                .map(|winner| (winner.unwrap().is_ipv4(), clock.now() - start))
        };
        for prefix in [1, 4, 8, 16] {
            assert_eq!(dial(prefix, 0, true, 10000), Some((true, 250 * MS)));
            assert_eq!(dial(prefix, 10, true, 400), Some((true, 260 * MS)));
        }
        assert_eq!(dial(4, 200, false, 400), None);
        assert_eq!(dial(4, 200, false, 10000), Some((true, 450 * MS)));
        assert_eq!(dial(4, 300, false, 10000), Some((false, 510 * MS)));
    }

    #[test]
    fn stable_starts_and_original_last_error() {
        use std::net::{Ipv4Addr, Ipv6Addr};
        let v4 = |port| SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let v6 = |port| SocketAddr::from((Ipv6Addr::LOCALHOST, port));
        for (list, expected) in [
            (vec![v6(1), v6(2), v6(3)], vec![1, 2, 3]),
            (vec![v4(1), v4(2), v4(2), v6(3), v6(4)], vec![1, 3, 2, 4, 2]),
            (vec![v6(1), v4(2), v4(3), v6(4), v4(5)], vec![1, 2, 4, 3, 5]),
        ] {
            for stagger in [false, true] {
                let mut starts = Vec::new();
                let clock = TestClock::new();
                let race = first_connected(&list, LIMIT, |addr| {
                    starts.push(addr.port());
                    async move {
                        if stagger && addr.port() == 1 {
                            Timer::after(600 * MS).await;
                        }
                        Err::<(), _>(io::Error::from_raw_os_error(addr.port().into()))
                    }
                });
                let error = clock.run_until(&LocalExecutor::new(), race).unwrap_err();
                assert_eq!(starts, expected);
                assert_eq!(
                    error.raw_os_error(),
                    Some(list.last().unwrap().port().into())
                );
                assert!(!clock.advance_to_next());
            }
        }
    }

    #[test]
    fn cancellation_and_out_of_order_errors() {
        check(&[Silent, Silent, Silent], Some(400 * MS));
        check(&[Silent, Refuses(1)], None);
        check(&[Answers(400), Answers(1)], None);
    }
}
