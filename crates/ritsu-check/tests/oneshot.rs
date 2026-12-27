//! `ritsu::channel::oneshot`: one value, or the news that a side is gone.
use ritsu_check::{check, Call, Dropped, Effort, Generate, Ledger, Payload, Rng, Spec, Subject};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Slot {
    value: Option<u32>,
    sender_gone: bool,
    receiver_gone: bool,
}

// Each endpoint serves one operation in a run, because it is used up.
#[derive(Clone, Copy, Debug)]
enum Op {
    Send(u32),
    DropSender,
    Receive,
    DropReceiver,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    Done,
    Returned(u32),
    Received(u32),
    Closed,
}

impl Spec for Slot {
    type Op = Op;
    type Ret = Ret;

    fn step(&mut self, op: &Op) -> Option<Ret> {
        Some(match *op {
            Op::Send(value) if self.receiver_gone => Ret::Returned(value),
            Op::Send(value) => {
                self.value = Some(value);
                self.sender_gone = true;
                Ret::Done
            }
            Op::DropSender => {
                self.sender_gone = true;
                Ret::Done
            }
            Op::Receive => match self.value.take() {
                Some(value) => Ret::Received(value),
                None if self.sender_gone => Ret::Closed,
                None => return None,
            },
            Op::DropReceiver => {
                self.value = None;
                self.receiver_gone = true;
                Ret::Done
            }
            Op::Nothing => Ret::Done,
        })
    }

    // The call only borrows the receiver, which stays.
    fn dropped(&self, _: &Op) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Slot {
    fn initial(_: &mut Rng) -> Self {
        Self::default()
    }

    fn op(&self, rng: &mut Rng, serial: u32) -> Op {
        match (serial, rng.below(4)) {
            (0, 0) => Op::DropSender,
            (0, _) => Op::Send(serial),
            (1, 0) => Op::DropReceiver,
            (1, _) => Op::Receive,
            _ => Op::Nothing,
        }
    }
}

// Two operations matter, so short programs and many orders.
const EFFORT: Effort = Effort {
    sequences: (3_000, 8),
    size: (3, 1),
    ..Effort::PUSH
};

check!(oneshot, Slot, lib => {
    use lib::channel::oneshot::{channel, Receiver, Sender};
    use std::{future::Future, pin::Pin, sync::Mutex};

    pub struct Real {
        // Never locked during a call into the channel.
        sender: Mutex<Option<Sender<Payload>>>,
        receiver: Mutex<Option<Receiver<Payload>>>,
        ledger: Ledger,
    }

    impl Subject<Slot> for Real {
        fn new(_: &Slot, ledger: &Ledger) -> Self {
            let (sender, receiver) = channel();
            Self {
                sender: Mutex::new(Some(sender)),
                receiver: Mutex::new(Some(receiver)),
                ledger: ledger.clone(),
            }
        }

        fn start<'a>(&'a self, op: &'a Op) -> Call<'a, Ret> {
            Box::pin(async move {
                let sender = || self.sender.lock().unwrap().take().expect("used once");
                match *op {
                    Op::Send(value) => {
                        let sender = sender();
                        match sender.send(self.ledger.payload(value)) {
                            Ok(()) => Ret::Done,
                            Err(back) => Ret::Returned(back.value),
                        }
                    }
                    Op::DropSender => {
                        let sender = sender();
                        drop(sender);
                        Ret::Done
                    }
                    Op::Receive => {
                        let result = std::future::poll_fn(|cx| {
                            let mut receiver = self.receiver.lock().unwrap().take().unwrap();
                            let result = Pin::new(&mut receiver).poll(cx);
                            *self.receiver.lock().unwrap() = Some(receiver);
                            result
                        });
                        match result.await {
                            Ok(got) => Ret::Received(got.value),
                            Err(_) => Ret::Closed,
                        }
                    }
                    Op::DropReceiver => {
                        let receiver = self.receiver.lock().unwrap().take();
                        drop(receiver);
                        Ret::Done
                    }
                    Op::Nothing => Ret::Done,
                }
            })
        }
    }
} as Real, EFFORT);
