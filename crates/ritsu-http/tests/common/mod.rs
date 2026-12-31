//! A scripted in-memory stream and a bounded test driver.
#![allow(dead_code)]
use ritsu::io::{AsyncRead, AsyncWrite};
use std::{
    collections::VecDeque,
    future::{pending, Future},
    io,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

/// Run on one thread, failing instead of hanging.
pub fn within<T>(future: impl Future<Output = T>) -> T {
    ritsu::LocalExecutor::new()
        .run_until(ritsu::time::timeout(Duration::from_secs(30), future))
        .expect("test timed out")
}

pub enum Step {
    /// Available at once.
    Data(Vec<u8>),
    /// Available once the output contains this text.
    After(&'static str, Vec<u8>),
    /// Available one byte at a time, each after this delay.
    Drip(Duration, Vec<u8>),
    /// The next step begins after this delay.
    Pause(Duration),
    /// Stay pending until this read is dropped, then move to the next step.
    Miss,
    /// Interrupt just one read.
    Interrupt,
    /// Never becomes readable again.
    Stall,
    /// Fail the read.
    Reset,
    /// Fail the read once the output contains this text.
    ResetAfter(&'static str),
}

#[derive(Clone, Default)]
pub struct Output(Arc<Mutex<Vec<u8>>>, Arc<AtomicUsize>, Arc<AtomicUsize>);
impl Output {
    /// With one recorder and no snapshots, only the stream holds another reference.
    pub fn sole_owner(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }
    /// Calls that wrote something.
    pub fn writes(&self) -> usize {
        self.1.load(Ordering::Relaxed)
    }
    /// Read attempts, including ones that are dropped or interrupted.
    pub fn reads(&self) -> usize {
        self.2.load(Ordering::Relaxed)
    }
    /// Everything written so far.
    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
    /// As text, without the Date lines.
    pub fn text(&self) -> String {
        let text = String::from_utf8(self.bytes()).unwrap();
        text.split_inclusive("\r\n")
            .filter(|line| !line.starts_with("Date: "))
            .collect()
    }
}

/// End of the script is the end of the stream.
pub struct Script {
    steps: VecDeque<Step>,
    output: Output,
    /// Bytes accepted per write. Zero blocks every write.
    pub write_size: usize,
    /// Take several buffers at once.
    pub vectored: bool,
    /// Writes and flushes fail this often before the next one succeeds, if at all.
    pub interrupts: Option<usize>,
}
impl Script {
    pub fn new(steps: impl IntoIterator<Item = Step>) -> (Self, Output) {
        let output = Output::default();
        let script = Self {
            steps: steps.into_iter().collect(),
            output: output.clone(),
            write_size: usize::MAX,
            vectored: false,
            interrupts: None,
        };
        (script, output)
    }
    pub fn text(text: &str) -> (Self, Output) {
        Self::new([Step::Data(text.into())])
    }
    /// An interruption says nothing about the output. The run after a success differs.
    fn interrupt(&mut self) -> io::Result<()> {
        match &mut self.interrupts {
            Some(left @ 1..) => {
                *left -= 1;
                return Err(io::ErrorKind::Interrupted.into());
            }
            Some(left) => *left = [1, 0, 2][self.output.writes() % 3],
            None => (),
        }
        Ok(())
    }
}
impl AsyncRead for Script {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.output.2.fetch_add(1, Ordering::Relaxed);
        while let Some(Step::Pause(delay)) = self.steps.front() {
            ritsu::time::sleep(*delay).await;
            self.steps.pop_front();
        }
        if let Some(Step::Drip(delay, bytes)) = self.steps.front_mut() {
            ritsu::time::sleep(*delay).await;
            dst[0] = bytes.remove(0);
            if bytes.is_empty() {
                self.steps.pop_front();
            }
            return Ok(1);
        }
        let ready = match self.steps.front() {
            None => return Ok(0),
            Some(Step::Miss) => {
                self.steps.pop_front();
                return pending().await;
            }
            Some(Step::Interrupt) => {
                self.steps.pop_front();
                return Err(io::ErrorKind::Interrupted.into());
            }
            Some(Step::Reset) => return Err(io::ErrorKind::ConnectionReset.into()),
            Some(Step::ResetAfter(text)) if self.output.text().contains(text) => {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            Some(Step::Stall | Step::ResetAfter(_)) => false,
            Some(Step::Data(_) | Step::Drip(..) | Step::Pause(_)) => true,
            Some(Step::After(text, _)) => self.output.text().contains(text),
        };
        if !ready {
            pending::<()>().await;
        }
        let (Some(Step::Data(data)) | Some(Step::After(_, data))) = self.steps.front_mut() else {
            unreachable!()
        };
        let count = data.len().min(dst.len());
        dst[..count].copy_from_slice(&data[..count]);
        data.drain(..count);
        if data.is_empty() {
            self.steps.pop_front();
        }
        Ok(count)
    }
}
impl AsyncWrite for Script {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.interrupt()?;
        let count = src.len().min(self.write_size);
        if count == 0 {
            pending::<()>().await;
        }
        self.output.1.fetch_add(1, Ordering::Relaxed);
        self.output
            .0
            .lock()
            .unwrap()
            .extend_from_slice(&src[..count]);
        Ok(count)
    }
    async fn write_vectored<'a>(&'a mut self, parts: &'a [io::IoSlice<'a>]) -> io::Result<usize> {
        if self.vectored {
            let all: Vec<u8> = parts.iter().flat_map(|part| part.iter().copied()).collect();
            return self.write(&all).await;
        }
        let first = parts.iter().find(|part| !part.is_empty());
        self.write(first.unwrap()).await
    }
    async fn flush(&mut self) -> io::Result<()> {
        self.interrupt()
    }
    fn is_write_vectored(&self) -> bool {
        self.vectored
    }
}

/// Two connected streams with a small buffer in each direction. Each side
/// blocks when its peer stops reading.
pub fn pipe(capacity: usize) -> (End, End) {
    let (a, b) = (Arc::default(), Arc::default());
    let end = |read: &Arc<Mutex<Lane>>, write: &Arc<Mutex<Lane>>| End {
        read: read.clone(),
        write: write.clone(),
        capacity,
    };
    (end(&a, &b), end(&b, &a))
}

#[derive(Default)]
struct Lane {
    bytes: VecDeque<u8>,
    closed: bool,
    waiting: Vec<std::task::Waker>,
}
impl Lane {
    fn wake(&mut self) {
        self.waiting.drain(..).for_each(std::task::Waker::wake);
    }
}

pub struct End {
    read: Arc<Mutex<Lane>>,
    write: Arc<Mutex<Lane>>,
    capacity: usize,
}
impl Drop for End {
    fn drop(&mut self) {
        for lane in [&self.read, &self.write] {
            let mut lane = lane.lock().unwrap();
            lane.closed = true;
            lane.wake();
        }
    }
}
/// Wait for a condition of a lane. Dropping the wait changes nothing.
async fn on<T>(lane: &Mutex<Lane>, mut act: impl FnMut(&mut Lane) -> Option<T>) -> T {
    std::future::poll_fn(|cx| {
        let mut lane = lane.lock().unwrap();
        match act(&mut lane) {
            Some(value) => {
                lane.wake();
                std::task::Poll::Ready(value)
            }
            None => {
                lane.waiting.push(cx.waker().clone());
                std::task::Poll::Pending
            }
        }
    })
    .await
}
impl AsyncRead for End {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let count = on(&self.read, |lane| {
            let count = lane.bytes.len().min(dst.len());
            for (slot, byte) in dst.iter_mut().zip(lane.bytes.drain(..count)) {
                *slot = byte;
            }
            (count > 0 || lane.closed).then_some(count)
        });
        Ok(count.await)
    }
}
impl AsyncWrite for End {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        let capacity = self.capacity;
        on(&self.write, |lane| {
            if lane.closed {
                return Some(Err(io::ErrorKind::BrokenPipe.into()));
            }
            let count = src.len().min(capacity - lane.bytes.len());
            lane.bytes.extend(&src[..count]);
            (count > 0).then_some(Ok(count))
        })
        .await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        let mut lane = self.write.lock().unwrap();
        lane.closed = true;
        lane.wake();
        Ok(())
    }
}
