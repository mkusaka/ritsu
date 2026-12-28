//! `OnceCell`, and `Condvar` through what it is for: waiting for a condition.
use ritsu_check::{check, Call, Dropped, Generate, Kept, Ledger, Payload, Rng, Spec, Subject};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Once(Option<u32>);

#[derive(Clone, Copy, Debug)]
enum OnceOp {
    Get,
    Wait,
    Set(u32),
    Init(u32),
    /// Its initializer yields once before it has the value.
    SlowInit(u32),
    FailedInit(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnceRet {
    Nothing,
    Value(u32),
    Set,
    Rejected(u32),
    Failed(u32),
}

impl Spec for Once {
    type Op = OnceOp;
    type Ret = OnceRet;
    fn step(&mut self, op: &OnceOp) -> Option<OnceRet> {
        Some(match (*op, self.0) {
            (OnceOp::Set(value), Some(_)) => OnceRet::Rejected(value),
            (_, Some(value)) => OnceRet::Value(value),
            (OnceOp::Get, None) => OnceRet::Nothing,
            (OnceOp::Wait, None) => return None,
            (OnceOp::Set(value), None) => {
                self.0 = Some(value);
                OnceRet::Set
            }
            (OnceOp::Init(value) | OnceOp::SlowInit(value), None) => {
                self.0 = Some(value);
                OnceRet::Value(value)
            }
            // The next caller can still succeed.
            (OnceOp::FailedInit(value), None) => OnceRet::Failed(value),
        })
    }
    fn kept(&self, _: &OnceOp) -> Kept {
        Kept::HoldsAll
    }
    fn dropped(&self, _: &OnceOp) -> Dropped {
        Dropped::NoEffect
    }
    // One atomic load.
    fn may_be_stale(&self, op: &OnceOp) -> bool {
        matches!(op, OnceOp::Get)
    }
}

impl Generate for Once {
    fn initial(_: &mut Rng) -> Self {
        Self(None)
    }
    fn op(&self, rng: &mut Rng, serial: u32) -> OnceOp {
        match rng.below(12) {
            0 => OnceOp::Get,
            1..=4 => OnceOp::Wait,
            5 => OnceOp::Set(serial),
            6 => OnceOp::Init(serial),
            7 | 8 => OnceOp::SlowInit(serial),
            _ => OnceOp::FailedInit(serial),
        }
    }
}

// Let others run before the value is there.
async fn pause() {
    let mut first = true;
    std::future::poll_fn(|cx| {
        if std::mem::take(&mut first) {
            cx.waker().wake_by_ref();
            return std::task::Poll::Pending;
        }
        std::task::Poll::Ready(())
    })
    .await;
}

check!(once, Once, lib => {
    pub struct Real(lib::sync::OnceCell<Payload>, Ledger);
    impl Subject<Once> for Real {
        fn new(_: &Once, ledger: &Ledger) -> Self {
            Self(lib::sync::OnceCell::new(), ledger.clone())
        }
        fn start<'a>(&'a self, op: &'a OnceOp) -> Call<'a, OnceRet> {
            let there = |value: &Payload| OnceRet::Value(value.value);
            Box::pin(async move {
                match *op {
                    OnceOp::Get => self.0.get().map_or(OnceRet::Nothing, there),
                    OnceOp::Wait => there(self.0.wait().await),
                    OnceOp::Set(value) => match self.0.set(self.1.payload(value)).await {
                        Ok(()) => OnceRet::Set,
                        Err(back) => OnceRet::Rejected(back.value),
                    },
                    OnceOp::Init(value) => {
                        there(self.0.get_or_init(|| async { self.1.payload(value) }).await)
                    }
                    OnceOp::SlowInit(value) => {
                        let init = || async {
                            let value = self.1.payload(value);
                            pause().await;
                            value
                        };
                        there(self.0.get_or_init(init).await)
                    }
                    OnceOp::FailedInit(value) => {
                        let result = self.0.get_or_try_init(|| async {
                            pause().await;
                            Err(self.1.payload(value))
                        });
                        match result.await {
                            Ok(value) => there(value),
                            Err(error) => OnceRet::Failed(error.value),
                        }
                    }
                }
            })
        }
    }
} as Real);

/// A counter behind a mutex. Taking waits until it is not zero.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Counter(usize);

#[derive(Clone, Copy, Debug)]
enum CounterOp {
    Take,
    Add,
    AddTwo,
}

impl Spec for Counter {
    type Op = CounterOp;
    type Ret = ();
    fn step(&mut self, op: &CounterOp) -> Option<()> {
        self.0 = match op {
            CounterOp::Take => self.0.checked_sub(1)?,
            CounterOp::Add => self.0 + 1,
            CounterOp::AddTwo => self.0 + 2,
        };
        Some(())
    }
    fn kept(&self, _: &CounterOp) -> Kept {
        Kept::HoldsAll
    }
    // Nothing waits after the change.
    fn dropped(&self, _: &CounterOp) -> Dropped {
        Dropped::NoEffect
    }
}

impl Generate for Counter {
    fn initial(rng: &mut Rng) -> Self {
        Self(rng.below(2))
    }
    fn op(&self, rng: &mut Rng, _: u32) -> CounterOp {
        match rng.below(8) {
            0..=4 => CounterOp::Take,
            5 | 6 => CounterOp::Add,
            _ => CounterOp::AddTwo,
        }
    }
}

check!(condvar, Counter, lib => {
    pub struct Real {
        count: lib::sync::Mutex<usize>,
        changed: lib::sync::Condvar,
    }
    impl Subject<Counter> for Real {
        fn new(initial: &Counter, _: &Ledger) -> Self {
            Self {
                count: lib::sync::Mutex::new(initial.0),
                changed: lib::sync::Condvar::new(),
            }
        }
        fn start<'a>(&'a self, op: &'a CounterOp) -> Call<'a, ()> {
            Box::pin(async move {
                let guard = self.count.lock().await;
                match op {
                    CounterOp::Take => {
                        *self.changed.wait_while(guard, |count| *count == 0).await -= 1;
                    }
                    CounterOp::Add => {
                        { let mut guard = guard; *guard += 1; }
                        self.changed.notify_one();
                    }
                    CounterOp::AddTwo => {
                        { let mut guard = guard; *guard += 2; }
                        self.changed.notify_all();
                    }
                }
            })
        }
    }
} as Real);
