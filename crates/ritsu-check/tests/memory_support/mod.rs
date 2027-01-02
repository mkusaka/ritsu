//! Test-only budget results. Import `process.rs` alone for a cheap process census.
#![allow(dead_code)] // Each integration binary chooses the assertions it uses.

pub mod heap;

#[allow(unused_macros)]
macro_rules! assert_no_alloc {
    ($name:expr, $body:block) => {
        $crate::memory::heap::heap(
            $name,
            $crate::memory::Level::Deny,
            $crate::memory::heap::Limits::NO_ALLOC,
            || $body,
        )
        .0
    };
}
#[allow(unused_imports)]
pub(crate) use assert_no_alloc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Allow,
    Warn,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Over,
    Inconclusive,
    NotFound,
}

pub struct Metric {
    pub unit: &'static str,
    pub observed: usize,
    pub limit: usize,
}

impl std::fmt::Display for Metric {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            out,
            "{}: observed {}, limit {}",
            self.unit, self.observed, self.limit
        )
    }
}

pub fn compare(metric: &Metric) -> Verdict {
    if metric.observed > metric.limit {
        Verdict::Over
    } else {
        Verdict::Pass
    }
}

#[track_caller]
pub fn enforce(name: &str, level: Level, verdict: Verdict, detail: impl FnOnce(&mut String)) {
    if verdict == Verdict::Pass || level == Level::Allow {
        return;
    }
    let mut message = format!("memory assertion {name}: {verdict:?}");
    detail(&mut message);
    match level {
        Level::Deny => panic!("{message}"),
        Level::Warn => eprintln!("{message}"),
        Level::Allow => (),
    }
}

#[track_caller]
pub fn future<F: std::future::Future>(
    name: &str,
    level: Level,
    limit: usize,
    value: F,
) -> (F, Verdict) {
    let metric = Metric {
        unit: "future bytes",
        observed: size_of::<F>(),
        limit,
    };
    let verdict = compare(&metric);
    enforce(name, level, verdict, |out| {
        use std::fmt::Write;
        let _ = write!(out, "\n{metric}");
    });
    (value, verdict)
}
