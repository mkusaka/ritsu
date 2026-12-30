#![feature(proc_macro_hygiene)]
#![allow(dead_code)]
#[path = "../src/supervisor/restarts.rs"]
mod restarts;
use restarts::{charge, Phase};
use std::collections::VecDeque;
use vstd::prelude::*;

verus! {
// An arbitrary stream for one child. End stands for delivery from runs.next,
// not cancellation, expiry or a poll of the abort hook.
enum Event {
    Due,
    Cancel,
    End { stop_group: bool, cutoff: u64 },
}

fn runs(events: &Vec<Event>, max: usize) {
    let mut phase = Phase::Waiting(0usize);
    let mut recent = VecDeque::<u64>::new();
    let mut i = 0usize;
    let ghost mut starts: int = 0;
    let ghost mut ends: int = 0;
    while i < events.len()
        invariant
            i <= events.len(), recent@.len() <= max,
            starts == ends + (if phase is Waiting { 0int } else { 1int }),
        decreases events.len() - i,
    {
        match events[i] {
            Event::Due => {
                let start = phase.begin(i, |_| true, || ((), ()));
                if start.is_some() {
                    assert(starts == ends);
                    proof { starts = starts + 1; }
                }
            },
            Event::Cancel => { phase.stop(); },
            Event::End { stop_group, cutoff } => {
                if !matches!(phase, Phase::Waiting(_)) {
                    let stopped = if stop_group { Some(()) } else { None };
                    let running = matches!(phase, Phase::Running { .. });
                    let allowed = running && charge(&mut recent, i as u64, max, |at| at < cutoff);
                    let next = phase.finish(i, stopped, |_: usize| -> (r: Result<usize, ()>)
                        ensures r.is_ok() == allowed,
                    { if allowed { Ok(i) } else { Err(()) } });
                    if running { assert(next.is_ok() == allowed); }
                    else { assert(next.is_ok() == !stop_group); }
                    if next.is_err() { return; }
                    proof { ends = ends + 1; }
                }
            },
        }
        i += 1;
    }
}
}
fn main() {}
