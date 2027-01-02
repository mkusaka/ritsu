//! One JSON object per line on stderr. Every line written while a request is
//! served carries its id, also from code that knows nothing about requests.
use ritsu::{
    channel::{self, mpsc},
    io::{AsyncWrite, Transfer},
    stdio,
};
use std::{
    fmt::{Display, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
    time::SystemTime,
};

ritsu::task_local! {
    /// The id of the request served by this future.
    pub static REQUEST: String;
}

static LINES: OnceLock<channel::Sender<String>> = OnceLock::new();
/// Lines rejected by the queue, or batches that returned a write error.
pub static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Queue one line. Never waits, so destructors can call it. A full queue
/// drops the line and counts it.
pub fn event(level: &str, message: &str, fields: &[(&str, &dyn Display)]) {
    let Some(lines) = LINES.get() else { return };
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let mut line = format!("{{\"time\":{}.{:03}", time.as_secs(), time.subsec_millis());
    push(&mut line, "level", &level);
    push(&mut line, "message", &message);
    let _ = REQUEST.try_with(|id| push(&mut line, "request", id));
    for (name, value) in fields {
        push(&mut line, name, value);
    }
    line.push_str("}\n");
    if lines.try_send(line).is_err() {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

/// Values are always strings, so nothing a client sends can forge a field.
fn push(line: &mut String, name: &str, value: &dyn Display) {
    let _ = write!(line, ",\"{name}\":\"");
    for c in value.to_string().chars() {
        let _ = match c {
            '"' | '\\' => write!(line, "\\{c}"),
            c if c.is_control() => write!(line, "\\u{:04x}", c as u32),
            c => write!(line, "{c}"),
        };
    }
    line.push('"');
}

/// Log panics as lines as well. The runtime contains them, but the default
/// hook would write plain text between the lines.
pub fn capture_panics() {
    std::panic::set_hook(Box::new(|panic| {
        let text = panic.payload_as_str().unwrap_or("unknown panic");
        let place = panic.location().map(ToString::to_string);
        let place = place.unwrap_or_default();
        event("error", "panic", &[("text", &text), ("place", &place)]);
    }));
}

/// The task that writes queued lines.
pub struct Writer(mpsc::Receiver<String>);

/// Start accepting lines. Returns None if called twice.
pub fn install() -> Option<Writer> {
    let (tx, rx) = mpsc::bounded(8192);
    LINES.set(tx).ok()?;
    Some(Writer(rx))
}

impl Writer {
    /// Write lines until [close] and until the queue is empty.
    pub async fn run(self) {
        self.write_to(stdio::stderr(), &DROPPED).await;
    }

    async fn write_to(mut self, mut output: impl AsyncWrite, dropped: &AtomicU64) {
        while let Ok(mut line) = self.0.recv().await {
            // Write what is waiting in one call.
            while line.len() < 32 * 1024 {
                match self.0.try_recv() {
                    Ok(next) => line.push_str(&next),
                    Err(_) => break,
                }
            }
            // Stdio can finish an already submitted write after its waiter is
            // dropped. Wait for the result; the server bounds the shutdown drain.
            if Transfer::new(line.as_bytes())
                .write_all(&mut output)
                .await
                .is_err()
            {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Stop accepting lines and let the writer end.
pub fn close() {
    if let Some(lines) = LINES.get() {
        lines.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ritsu::time::TestClock;
    use std::{
        future::{poll_fn, Future},
        io,
        pin::pin,
        sync::{atomic::AtomicBool, Mutex},
        task::{Context, Poll, Waker},
        time::Duration,
    };

    struct Delayed<'a> {
        ready: &'a AtomicBool,
        bytes: &'a Mutex<Vec<u8>>,
    }

    impl AsyncWrite for Delayed<'_> {
        async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            // The blocking writer can commit bytes before reporting its result.
            self.bytes.lock().unwrap().extend_from_slice(bytes);
            poll_fn(|_| {
                if self.ready.load(Ordering::Relaxed) {
                    Poll::Ready(Ok(bytes.len()))
                } else {
                    Poll::Pending
                }
            })
            .await
        }
    }

    #[test]
    fn a_slow_log_write_is_not_discarded_during_service() {
        let (send, receive) = mpsc::bounded(1);
        send.try_send("line\n".to_owned()).unwrap();
        send.close();
        let clock = TestClock::new();
        let _hold = clock.hold_auto_advance();
        let dropped = AtomicU64::new(0);
        let ready = AtomicBool::new(false);
        let bytes = Mutex::new(Vec::new());
        let writer = Writer(receive).write_to(
            Delayed {
                ready: &ready,
                bytes: &bytes,
            },
            &dropped,
        );
        let mut writer = pin!(writer);
        let mut cx = Context::from_waker(Waker::noop());
        clock.enter(|| {
            assert!(writer.as_mut().poll(&mut cx).is_pending());
            clock.advance(Duration::from_secs(6));
            let stalled = writer.as_mut().poll(&mut cx);
            assert_eq!(*bytes.lock().unwrap(), b"line\n");
            assert_eq!(dropped.load(Ordering::Relaxed), 0);
            assert_eq!(stalled, Poll::Pending);
            ready.store(true, Ordering::Relaxed);
            assert_eq!(writer.as_mut().poll(&mut cx), Poll::Ready(()));
        });
        assert_eq!(*bytes.lock().unwrap(), b"line\n");
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn values_cannot_end_the_line_or_the_string() {
        let mut line = String::new();
        super::push(&mut line, "path", &"/a\"b\\c\n\u{1b}");
        assert_eq!(line, r#","path":"/a\"b\\c\u000a\u001b""#);
    }
}
