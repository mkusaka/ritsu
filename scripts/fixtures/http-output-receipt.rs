//! Standalone receipt trial; no runtime or transport dependency.
#![allow(dead_code)]
use std::{future::Future, io};

#[derive(Default, PartialEq, Eq)]
enum State {
    #[default]
    Start,
    Uncommitted,
    Written,
}

#[derive(Default)]
pub struct Output(State);

pub struct Receipt<'a>(&'a mut Output);

impl Output {
    pub async fn write(
        &mut self,
        write_and_flush: impl Future<Output = io::Result<()>>,
    ) -> io::Result<Receipt<'_>> {
        if self.0 == State::Uncommitted {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.0 = State::Uncommitted;
        write_and_flush.await?;
        self.0 = State::Written;
        self.receipt()
    }

    pub fn receipt(&mut self) -> io::Result<Receipt<'_>> {
        if self.0 != State::Written {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(Receipt(self))
    }
}

impl Receipt<'_> {
    pub fn finish(self) {}
    pub fn skip_head_body(self) {}
}

#[test]
fn only_written_output_can_finish_or_discard() {
    use std::{
        future::{pending, ready},
        pin::pin,
        task::{Context, Poll, Waker},
    };
    let mut cx = Context::from_waker(Waker::noop());
    let mut output = Output::default();
    assert!(output.receipt().is_err());
    {
        let mut writing = pin!(output.write(pending()));
        assert!(writing.as_mut().poll(&mut cx).is_pending());
    }
    assert!(output.receipt().is_err());
    let mut retry = pin!(output.write(ready(Ok(()))));
    assert!(matches!(retry.as_mut().poll(&mut cx), Poll::Ready(Err(_))));

    let mut output = Output::default();
    {
        let mut writing = pin!(output.write(ready(Ok(()))));
        let Poll::Ready(Ok(receipt)) = writing.as_mut().poll(&mut cx) else {
            panic!("expected checked completion");
        };
        receipt.finish();
    }
    drop(output.write(pending())); // An unpolled future did not start a write.
    output.receipt().unwrap().skip_head_body();
    {
        let mut writing = pin!(output.write(ready(Err(io::ErrorKind::BrokenPipe.into()))));
        assert!(matches!(
            writing.as_mut().poll(&mut cx),
            Poll::Ready(Err(_))
        ));
    }
    assert!(output.receipt().is_err());
}
