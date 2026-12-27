//! When each step of a shutdown was reached. The log cannot tell, because the
//! task that writes it may wait for a blocked worker.
use std::{
    fmt::Write,
    sync::Mutex,
    time::{Instant, SystemTime},
};

static REACHED: Mutex<Vec<(&str, Instant, SystemTime)>> = Mutex::new(Vec::new());

/// Remember that this step is done.
pub fn reached(name: &'static str) {
    let now = (name, Instant::now(), SystemTime::now());
    REACHED.lock().unwrap().push(now);
}

/// One line with the microseconds from the first step to each one. The first and
/// last one also have the time since the epoch, to compare with another process.
pub fn report() -> String {
    let reached = REACHED.lock().unwrap();
    let mut line = "shutdown stages in us:".to_owned();
    let Some(((_, start, begin), (_, _, end))) = reached.first().zip(reached.last()) else {
        return line;
    };
    for (name, at, _) in reached.iter() {
        let _ = write!(line, " {name}={}", (*at - *start).as_micros());
    }
    let epoch = |time: &SystemTime| {
        let time = time.duration_since(SystemTime::UNIX_EPOCH);
        time.unwrap_or_default().as_micros()
    };
    let _ = write!(line, " from={} to={}", epoch(begin), epoch(end));
    line
}
