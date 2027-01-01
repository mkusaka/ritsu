//! Reachable cuts inside the operations that the Loom test observes at their ends.
//! One stock caller and two one-shot requests, in ticket order. Close can start
//! at any unlocked cut. Only successful word updates matter to the inventory.
use super::*;
use std::collections::HashSet;

const MOST: usize = 3;
const REQUEST: [usize; 2] = [3, 2];

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Guard {
    Free,
    Refill(usize, usize), // destination, units removed from central
    Stop(usize, usize),   // next part, units collected so far
    Restart(usize),
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct Cut {
    guard: Guard,
    free: usize,
    words: [u64; 2],
    held: usize,
    settle: Option<usize>,
    next: usize,
    waiting: BTreeMap<u64, (usize, u64)>,
    served: BTreeSet<u64>,
    told: [bool; 2],
    closing: bool,
}

impl Cut {
    fn check(&self) {
        let transit = match self.guard {
            Guard::Refill(_, n) | Guard::Stop(_, n) => n,
            _ => 0,
        };
        let kept = self.words.map(|w| (w & UNITS) as usize);
        let reserved: usize = self.served.iter().map(|&i| REQUEST[i as usize]).sum();
        let available =
            self.free + kept[0] + kept[1] + transit + usize::from(self.settle.is_some());
        assert_eq!(available + self.held + reserved, MOST, "{self:?}");
        if self.guard == Guard::Free {
            // Only the count and the words are inputs to the real sampling loop.
            let mut room = Room::with_batch(MOST, 2, 2);
            room.state.get_mut().unwrap().free = self.free;
            let parts = &mut room.stock.as_mut().unwrap().parts;
            for (part, word) in parts.iter_mut().zip(self.words) {
                *part.0.get_mut() = word;
                assert_eq!(
                    word & STOPPED != 0,
                    self.closing || !self.waiting.is_empty()
                );
            }
            assert_eq!(
                room.used(),
                self.held + reserved + usize::from(self.settle.is_some())
            );
            assert!(!self.closing || self.waiting.is_empty());
        }
        for &i in &self.served {
            assert!(self.told[i as usize] && !self.waiting.contains_key(&i));
        }
        if let Some((_, &(need, _))) = self.waiting.first_key_value() {
            assert!(self.words.iter().all(|w| w & STOPPED != 0));
            if available >= need {
                // With one returning caller, every uncollected return must
                // have a settle for that very part, or close is draining it.
                assert!(
                    (self.closing && matches!(self.guard, Guard::Stop(..)))
                        || self.settle.is_some_and(|p| self.free + kept[p] + 1 >= need),
                    "{self:?}"
                );
            }
        }
    }

    fn tell(&mut self, numbers: Vec<u64>) {
        for i in numbers {
            assert!(!std::mem::replace(&mut self.told[i as usize], true));
        }
    }

    fn resume(&mut self) {
        self.guard = if !self.closing && self.waiting.is_empty() {
            Guard::Restart(0)
        } else {
            Guard::Free
        };
    }

    fn register(&mut self) {
        let n = self.next;
        self.next += 1;
        let units = REQUEST[n];
        if line::take(&self.waiting, false, &mut self.free, units) {
            // An immediate grant can be returned centrally without joining.
            self.free += units;
            self.resume();
        } else {
            self.waiting.insert(n as u64, (units, n as u64));
            self.guard = Guard::Free;
        }
    }

    fn stock_steps(&self, todo: &mut Vec<Self>) {
        // The stock caller can race the lock holder, including between parts.
        if self.settle.is_some() || matches!(self.guard, Guard::Refill(..)) {
            return;
        }
        for p in 0..2 {
            let mut s = self.clone();
            let part = Part(AtomicU64::new(s.words[p]));
            if part.take() {
                s.words[p] = part.look();
                s.held += 1;
                todo.push(s);
            } else if self.guard == Guard::Free
                && !self.closing
                && self.waiting.is_empty()
                && self.free > 0
            {
                let n = self.free.min(2);
                s.free -= n;
                s.guard = Guard::Refill(p, n);
                todo.push(s);
            }
            if self.held > 0 {
                let mut s = self.clone();
                s.held -= 1;
                let part = Part(AtomicU64::new(s.words[p]));
                if cache_credit(&mut &part.0, 1, Some(4)) {
                    // Project away the return sequence: no empty scans here.
                    s.words[p] = part.look() & (UNITS | STOPPED);
                } else {
                    s.settle = Some(p);
                }
                todo.push(s);
            }
        }
    }

    fn advance(&self, todo: &mut Vec<Self>) {
        self.stock_steps(todo);
        let mut s = self.clone();
        match self.guard {
            Guard::Refill(p, n) => {
                s.held += 1;
                let part = Part(AtomicU64::new(s.words[p]));
                if cache_credit(&mut &part.0, n as u64 - 1, None) {
                    s.words[p] = part.look();
                } else {
                    s.free += n - 1;
                }
                s.guard = Guard::Free;
            }
            Guard::Stop(p, n) if p < 2 => {
                let part = Part(AtomicU64::new(s.words[p]));
                s.guard = Guard::Stop(p + 1, n + part.clear(true));
                s.words[p] = part.look();
            }
            Guard::Stop(_, n) => {
                s.free += n;
                if s.closing {
                    let waiting = std::mem::take(&mut s.waiting);
                    s.tell(waiting.values().map(|&(_, w)| w).collect());
                    assert!(waiting.keys().all(|&i| s.told[i as usize]));
                    s.guard = Guard::Free;
                } else {
                    s.register();
                }
            }
            Guard::Restart(p) => {
                s.words[p] &= !STOPPED;
                s.guard = if p == 0 {
                    Guard::Restart(1)
                } else {
                    Guard::Free
                };
            }
            Guard::Free => {
                if !self.closing {
                    s.closing = true;
                    s.guard = Guard::Stop(0, 0);
                    todo.push(s);
                    if self.next < REQUEST.len() {
                        let mut s = self.clone();
                        if self.waiting.is_empty() {
                            s.guard = Guard::Stop(0, 0);
                        } else {
                            s.register();
                        }
                        todo.push(s);
                    }
                }
                for &i in self.waiting.keys().chain(&self.served) {
                    let mut s = self.clone();
                    let (wake, _) = line::leave(
                        &mut s.waiting,
                        &mut s.served,
                        &mut s.free,
                        i,
                        REQUEST[i as usize],
                    );
                    s.tell(wake);
                    if !self.waiting.is_empty() {
                        s.resume();
                    }
                    todo.push(s);
                }
                let Some(p) = self.settle else { return };
                s = self.clone();
                s.settle = None;
                let part = Part(AtomicU64::new(s.words[p]));
                s.free += part.clear(s.closing || !s.waiting.is_empty()) + 1;
                s.words[p] = part.look();
                let wake = line::serve(&mut s.waiting, &mut s.served, &mut s.free);
                s.tell(wake);
                if !self.waiting.is_empty() {
                    s.resume();
                }
            }
        }
        todo.push(s);
    }
}

#[test]
fn every_stock_cut_preserves_inventory_and_service_debt() {
    let mut todo = vec![Cut {
        guard: Guard::Free,
        free: MOST,
        words: [0; 2],
        held: 0,
        settle: None,
        next: 0,
        waiting: BTreeMap::new(),
        served: BTreeSet::new(),
        told: [false; 2],
        closing: false,
    }];
    let mut seen = HashSet::new();
    while let Some(s) = todo.pop() {
        if seen.insert(s.clone()) {
            s.check();
            s.advance(&mut todo);
        }
    }
    assert!(seen
        .iter()
        .any(|s| s.settle.is_some() && s.waiting.len() == 2 && s.held == 0));
    assert!(seen
        .iter()
        .any(|s| s.served.contains(&1) && s.told == [true; 2]));
    eprintln!("{} reachable stock cuts", seen.len());
}
