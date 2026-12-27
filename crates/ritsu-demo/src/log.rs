//! One JSON object per line on stderr. Every line written while a request is
//! served carries its id, also from code that knows nothing about requests.
use ritsu::{
    channel::{self, mpsc},
    stdio,
    time::timeout,
};
use std::{
    fmt::{Display, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
    time::{Duration, SystemTime},
};

ritsu::task_local! {
    /// The id of the request served by this future.
    pub static REQUEST: String;
}

static LINES: OnceLock<channel::Sender<String>> = OnceLock::new();
/// Lines lost because stderr did not keep up.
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
    pub async fn run(mut self) {
        let mut stderr = stdio::stderr();
        while let Ok(mut line) = self.0.recv().await {
            // Write what is waiting in one call.
            while line.len() < 32 * 1024 {
                match self.0.try_recv() {
                    Ok(next) => line.push_str(&next),
                    Err(_) => break,
                }
            }
            // A reader that stopped reading must not keep the process alive.
            let written = timeout(Duration::from_secs(5), stderr.write_all(line.as_bytes())).await;
            if !matches!(written, Ok(Ok(()))) {
                DROPPED.fetch_add(1, Ordering::Relaxed);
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
    #[test]
    fn values_cannot_end_the_line_or_the_string() {
        let mut line = String::new();
        super::push(&mut line, "path", &"/a\"b\\c\n\u{1b}");
        assert_eq!(line, r#","path":"/a\"b\\c\u000a\u001b""#);
    }
}
