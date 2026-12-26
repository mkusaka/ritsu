//! A scripted in-memory stream and a bounded test driver.
#![allow(dead_code)]
use ritsu::io::{AsyncRead, AsyncWrite};
use std::{
    collections::VecDeque,
    future::{pending, Future},
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

/// Run on one thread, failing instead of hanging.
pub fn within<T>(future: impl Future<Output = T>) -> T {
    ritsu::LocalExecutor::new()
        .run_until(ritsu::io::timeout(Duration::from_secs(30), future))
        .expect("test timed out")
}

pub enum Step {
    /// Available at once.
    Data(Vec<u8>),
    /// Available once the output contains this text.
    After(&'static str, Vec<u8>),
    /// Never becomes readable again.
    Stall,
    /// Fail the read.
    Reset,
    /// Fail the read once the output contains this text.
    ResetAfter(&'static str),
}

#[derive(Clone, Default)]
pub struct Output(Arc<Mutex<Vec<u8>>>);
impl Output {
    /// Everything written so far, without the Date lines.
    pub fn text(&self) -> String {
        let bytes = self.0.lock().unwrap().clone();
        let text = String::from_utf8(bytes).unwrap();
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
}
impl Script {
    pub fn new(steps: impl IntoIterator<Item = Step>) -> (Self, Output) {
        let output = Output::default();
        let script = Self {
            steps: steps.into_iter().collect(),
            output: output.clone(),
            write_size: usize::MAX,
        };
        (script, output)
    }
    pub fn text(text: &str) -> (Self, Output) {
        Self::new([Step::Data(text.into())])
    }
}
impl AsyncRead for Script {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let ready = match self.steps.front() {
            None => return Ok(0),
            Some(Step::Reset) => return Err(io::ErrorKind::ConnectionReset.into()),
            Some(Step::ResetAfter(text)) if self.output.text().contains(text) => {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            Some(Step::Stall | Step::ResetAfter(_)) => false,
            Some(Step::Data(_)) => true,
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
        let count = src.len().min(self.write_size);
        if count == 0 {
            pending::<()>().await;
        }
        self.output
            .0
            .lock()
            .unwrap()
            .extend_from_slice(&src[..count]);
        Ok(count)
    }
}
