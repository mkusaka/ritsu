//! Several pending sends and receives on one channel. They are served in order,
//! lose to a newer caller at most once, and never miss a wake. The channel closes
//! with the last endpoint of a side. See channel_properties.rs for one call per
//! direction with exact reservations.
//!
//! PROPTEST_CASES sets the number of cases. A failing case is shrunk and stored
//! in channel_order_properties.regressions, which belongs into the repository.
use proptest::{
    collection::vec,
    prelude::*,
    test_runner::{Config, FileFailurePersistence, TestRunner},
};
use ritsu::channel;
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

fn config(cases: u32) -> Config {
    Config {
        cases: std::env::var("PROPTEST_CASES").map_or(cases, |text| text.parse().unwrap()),
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        source_file: Some(file!()),
        ..Config::default()
    }
}

/// Counts its wakes.
#[derive(Default)]
struct Bell(AtomicUsize);
impl Wake for Bell {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// A future polled by hand, with the waker of its last poll.
struct Waiter<T> {
    future: Pin<Box<dyn Future<Output = T>>>,
    bell: Arc<Bell>,
    /// When it was first polled, compared with others.
    turn: Option<usize>,
    /// Another caller took what it was woken for.
    overtaken: bool,
}
impl<T> Waiter<T> {
    fn new(future: impl Future<Output = T> + 'static) -> Self {
        Self {
            future: Box::pin(future),
            bell: Arc::default(),
            turn: None,
            overtaken: false,
        }
    }
    /// A new waker replaces the previous one, which must not be used again.
    fn poll(&mut self, renew: bool) -> Poll<T> {
        let woken = self.is_woken();
        if renew || woken {
            self.bell = Arc::default();
        }
        let waker = Waker::from(self.bell.clone());
        let result = self.future.as_mut().poll(&mut Context::from_waker(&waker));
        self.overtaken |= woken && result.is_pending();
        result
    }
    fn is_waiting(&self) -> bool {
        self.turn.is_some()
    }
    fn is_woken(&self) -> bool {
        self.bell.0.load(Ordering::Relaxed) > 0
    }
}

/// A wait can lose to a newer caller once. After that, one of the available
/// units is set aside for it. The turn is None for a caller that never waited.
fn check_turn<'a, T: 'a>(
    others: impl Iterator<Item = &'a Waiter<T>>,
    turn: Option<usize>,
    available: usize,
) {
    let older = |other: &&Waiter<T>| turn.is_none() || other.turn < turn;
    let reserved = others.filter(|other| other.overtaken).filter(older).count();
    assert!(available > reserved, "a wait lost twice to a newer caller");
}

fn pick<T>(list: &[T], index: usize) -> Option<usize> {
    (!list.is_empty()).then(|| index % list.len())
}

#[derive(Debug, Clone)]
enum ChannelOp {
    TrySend,
    /// Create a future, and poll it at once if set.
    Send(bool),
    PollSend(usize, bool),
    CancelSend(usize),
    TryRecv,
    Recv(bool),
    PollRecv(usize, bool),
    CancelRecv(usize),
    /// Poll whatever was woken until nothing is.
    Settle,
    Close,
    DropSender,
    DropReceiver,
}

fn channel_ops() -> impl Strategy<Value = Vec<ChannelOp>> {
    use ChannelOp::*;
    let index = 0..8usize;
    let poll = || (0..8usize, any::<bool>());
    let op = prop_oneof![
        40 => Just(TrySend),
        60 => prop::bool::weighted(0.8).prop_map(Send),
        40 => poll().prop_map(|(n, renew)| PollSend(n, renew)),
        30 => index.clone().prop_map(CancelSend),
        40 => Just(TryRecv),
        60 => prop::bool::weighted(0.8).prop_map(Recv),
        40 => poll().prop_map(|(n, renew)| PollRecv(n, renew)),
        30 => index.prop_map(CancelRecv),
        40 => Just(Settle),
        1 => Just(Close),
        1 => Just(DropSender),
        1 => Just(DropReceiver),
    ];
    vec(op, 0..80)
}

/// A value that shows whether it still exists.
type Value = (usize, Arc<()>);
type Sent = Result<(), channel::SendError<Value>>;
type Taken = Result<Value, channel::RecvError>;

struct Channel {
    capacity: usize,
    sender: Option<channel::Sender<Value>>,
    receiver: Option<channel::Receiver<Value>>,
    sends: Vec<(usize, Waiter<Sent>)>,
    recvs: Vec<Waiter<Taken>>,
    /// Accepted values that nobody has received.
    queue: VecDeque<usize>,
    closed: bool,
    next: usize,
    alive: Arc<()>,
    /// Everything woken is polled at once, so nobody can overtake a wait.
    strict: bool,
    /// First polls so far.
    turns: usize,
}

impl Channel {
    fn value(&mut self) -> Value {
        self.next += 1;
        (self.next, self.alive.clone())
    }

    fn accepted(&mut self, id: usize, turn: Option<usize>) {
        assert!(!self.closed && self.queue.len() < self.capacity);
        let room = self.capacity - self.queue.len();
        check_turn(self.sends.iter().map(|(_, wait)| wait), turn, room);
        self.queue.push_back(id);
    }

    fn received(&mut self, id: usize, turn: Option<usize>) {
        if !self.closed {
            check_turn(self.recvs.iter(), turn, self.queue.len());
        }
        assert_eq!(Some(id), self.queue.pop_front());
    }

    fn poll_send(&mut self, index: usize, renew: bool) {
        let others = self.sends.len() > 1;
        self.turns += 1;
        self.sends[index].1.turn.get_or_insert(self.turns);
        match self.sends[index].1.poll(renew) {
            Poll::Ready(result) => {
                let (id, wait) = self.sends.remove(index);
                let mut turns = self.sends.iter().filter_map(|(_, other)| other.turn);
                let first = turns.all(|turn| wait.turn < Some(turn));
                assert!(first || self.closed || !self.strict, "send {id} overtook");
                let turn = wait.turn;
                drop(wait);
                match result {
                    Ok(()) => self.accepted(id, turn),
                    Err(error) => {
                        assert!(self.closed);
                        assert_eq!(error.into_inner().0, id);
                    }
                }
            }
            // Room can only be set aside for another send.
            Poll::Pending => {
                assert!(!self.closed && (self.queue.len() == self.capacity || others));
            }
        }
        self.count_endpoints();
    }

    fn poll_recv(&mut self, index: usize, renew: bool) {
        let others = self.recvs.len() > 1;
        self.turns += 1;
        self.recvs[index].turn.get_or_insert(self.turns);
        match self.recvs[index].poll(renew) {
            Poll::Ready(result) => {
                let wait = self.recvs.remove(index);
                let mut turns = self.recvs.iter().filter_map(|other| other.turn);
                let first = turns.all(|turn| wait.turn < Some(turn));
                assert!(first || self.closed || !self.strict, "a receive overtook");
                let turn = wait.turn;
                drop(wait);
                match result {
                    Ok((id, _)) => self.received(id, turn),
                    Err(_) => assert!(self.closed && self.queue.is_empty()),
                }
            }
            Poll::Pending => {
                assert!(!self.closed && (self.queue.is_empty() || others));
            }
        }
        self.count_endpoints();
    }

    /// Run like an executor. Afterwards nothing may wait that could proceed,
    /// or a wake was lost.
    fn settle(&mut self) {
        loop {
            if let Some(index) = self.sends.iter().position(|(_, wait)| wait.is_woken()) {
                self.poll_send(index, false);
            } else if let Some(index) = self.recvs.iter().position(Waiter::is_woken) {
                self.poll_recv(index, false);
            } else {
                break;
            }
        }
        let sending = self
            .sends
            .iter()
            .filter(|(_, wait)| wait.is_waiting())
            .count();
        let receiving = self.recvs.iter().filter(|wait| wait.is_waiting()).count();
        assert!(sending == 0 || !self.closed && self.queue.len() == self.capacity);
        assert!(receiving == 0 || !self.closed && self.queue.is_empty());
    }

    fn step(&mut self, op: &ChannelOp) {
        match *op {
            ChannelOp::TrySend => {
                let value = self.value();
                let Some(sender) = &self.sender else { return };
                let id = value.0;
                match sender.try_send(value) {
                    Ok(()) => self.accepted(id, None),
                    Err(error) => {
                        assert_eq!(error.is_closed(), self.closed);
                        let waiting = self.sends.iter().any(|(_, wait)| wait.is_waiting());
                        let full = self.queue.len() == self.capacity || waiting;
                        assert!(self.closed || full);
                        assert_eq!(error.into_inner().0, id);
                    }
                }
            }
            ChannelOp::Send(poll) => {
                let value = self.value();
                let Some(sender) = self.sender.clone() else {
                    return;
                };
                let id = value.0;
                let future = async move { sender.send(value).await };
                self.sends.push((id, Waiter::new(future)));
                if poll {
                    self.poll_send(self.sends.len() - 1, false);
                }
            }
            ChannelOp::PollSend(index, renew) => {
                if let Some(index) = pick(&self.sends, index) {
                    self.poll_send(index, renew);
                }
            }
            ChannelOp::CancelSend(index) => {
                if let Some(index) = pick(&self.sends, index) {
                    drop(self.sends.remove(index));
                }
            }
            ChannelOp::TryRecv => {
                let Some(receiver) = &self.receiver else {
                    return;
                };
                match receiver.try_recv() {
                    Ok((id, _)) => self.received(id, None),
                    Err(error) if error.is_closed() => {
                        assert!(self.closed && self.queue.is_empty());
                    }
                    Err(_) => {
                        let waiting = self.recvs.iter().any(|wait| wait.is_waiting());
                        assert!(self.queue.is_empty() && !self.closed || waiting);
                    }
                }
            }
            ChannelOp::Recv(poll) => {
                if let Some(receiver) = self.receiver.clone() {
                    let future = async move { receiver.recv().await };
                    self.recvs.push(Waiter::new(future));
                    if poll {
                        self.poll_recv(self.recvs.len() - 1, false);
                    }
                }
            }
            ChannelOp::PollRecv(index, renew) => {
                if let Some(index) = pick(&self.recvs, index) {
                    self.poll_recv(index, renew);
                }
            }
            ChannelOp::CancelRecv(index) => {
                if let Some(index) = pick(&self.recvs, index) {
                    drop(self.recvs.remove(index));
                }
            }
            ChannelOp::Settle => self.settle(),
            ChannelOp::Close => {
                if let Some(sender) = &self.sender {
                    assert_eq!(sender.close(), !self.closed);
                    self.closed = true;
                }
            }
            ChannelOp::DropSender => self.sender = None,
            ChannelOp::DropReceiver => self.receiver = None,
        }
        self.count_endpoints();
        if let Some(sender) = &self.sender {
            assert_eq!(sender.len(), self.queue.len());
            assert_eq!(sender.is_closed(), self.closed);
        }
        if let Some(receiver) = &self.receiver {
            assert_eq!(receiver.len(), self.queue.len());
        }
        // Every queued or unsent value exists once, and no other does.
        let values = self.queue.len() + self.sends.len();
        assert_eq!(Arc::strong_count(&self.alive), 1 + values);
    }

    /// The last endpoint of a side closes the channel. Pending operations hold
    /// one each. Without receivers the queued values go as well.
    fn count_endpoints(&mut self) {
        if self.sender.is_none() && self.sends.is_empty() {
            self.closed = true;
        }
        if self.receiver.is_none() && self.recvs.is_empty() {
            self.closed = true;
            self.queue.clear();
        }
    }
}

#[test]
fn bounded_channels_agree_with_the_model() {
    let input = (1..4usize, channel_ops(), any::<bool>());
    let result = TestRunner::new(config(512)).run(&input, |(capacity, ops, strict)| {
        let (sender, receiver) = channel::bounded(capacity);
        let mut channel = Channel {
            capacity,
            sender: Some(sender),
            receiver: Some(receiver),
            sends: Vec::new(),
            recvs: Vec::new(),
            queue: VecDeque::new(),
            closed: false,
            next: 0,
            alive: Arc::new(()),
            strict,
            turns: 0,
        };
        for op in &ops {
            channel.step(op);
            if strict {
                channel.settle();
            }
        }
        channel.settle();
        let alive = channel.alive.clone();
        drop(channel);
        assert_eq!(Arc::strong_count(&alive), 1, "a value leaked");
        Ok(())
    });
    result.unwrap_or_else(|error| panic!("{error}"));
}
