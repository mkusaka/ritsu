//! The choice of the queue against the rule in plain words, and the table for the Python model.
//!
//! `RITSU_WRITE_TABLE=1 cargo test -p ritsu-core-proto --test place` writes the table again.
// Replay the historical proof input, not a runtime setting.
#[path = "../src/place.rs"]
mod place;
use place::{Batch, Limits};
use std::fmt::Write;

struct Case {
    me: usize,
    limits: Limits,
    asleep: Vec<bool>,
    stuck: Vec<bool>,
    lengths: Vec<u32>,
    homes: Vec<Option<usize>>,
}

/// The rule of docs/task-core-queues.md with everything read again for each task.
fn plain(case: &Case) -> Vec<usize> {
    let (me, workers) = (case.me, case.lengths.len());
    let mut lengths = case.lengths.clone();
    let may = |w: usize| w == me || !case.asleep[w] && !case.stuck[w];
    let choose = |lengths: &[u32], home: Option<usize>| {
        let shortest = (0..workers)
            .map(|step| (me + step) % workers)
            .filter(|&w| may(w))
            .min_by_key(|&w| lengths[w])
            .unwrap();
        let limit = |w: usize| {
            let Limits { num, den, slack } = case.limits;
            let (length, shortest) = (u128::from(lengths[w]), u128::from(lengths[shortest]));
            length * u128::from(den)
                > u128::from(num) * shortest + u128::from(slack) * u128::from(den)
        };
        match home {
            Some(home) if may(home) && !limit(home) => home,
            Some(home) if !may(home) && case.asleep[home] && !limit(me) => me,
            _ => shortest,
        }
    };
    case.homes
        .iter()
        .map(|&home| {
            let chosen = choose(&lengths, home);
            lengths[chosen] = lengths[chosen].saturating_add(1);
            chosen
        })
        .collect()
}

fn mask(bits: &[bool]) -> u64 {
    bits.iter()
        .enumerate()
        .map(|(w, &bit)| u64::from(bit) << w)
        .sum()
}

fn place(case: &Case) -> Vec<usize> {
    let mut lengths = case.lengths.clone();
    let (asleep, stuck) = (mask(&case.asleep), mask(&case.stuck));
    let mut batch = Batch::new(case.me, case.limits, asleep, stuck, &lengths);
    case.homes
        .iter()
        .map(|&home| batch.place(home, &mut lengths))
        .collect()
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn case(&mut self, workers: usize, tasks: usize, longest: u64) -> Case {
        const LIMITS: [(u16, u16, u16); 4] = [(3, 2, 8), (1, 1, 0), (2, 1, 16), (0, 1, 0)];
        let (num, den, slack) = LIMITS[self.below(4) as usize];
        let with_homes = self.below(4) != 0;
        let mut flags = |one_in| (0..workers).map(|_| self.below(one_in) == 0).collect();
        let (asleep, stuck) = (flags(4), flags(5));
        Case {
            me: self.below(workers as u64) as usize,
            limits: Limits { num, den, slack },
            asleep,
            stuck,
            lengths: (0..workers).map(|_| self.below(longest) as u32).collect(),
            homes: (0..tasks)
                .map(|_| {
                    (with_homes && self.below(8) != 0).then(|| self.below(workers as u64) as usize)
                })
                .collect(),
        }
    }
}

#[test]
fn the_choice_is_the_rule_in_plain_words() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for round in 0..if cfg!(miri) { 40 } else { 20_000 } {
        let workers = 1 + random.below(64) as usize;
        let longest = [3, 40, 1 << 32][round % 3];
        let tasks = random.below(129) as usize;
        let case = random.case(workers, tasks, longest);
        assert_eq!(place(&case), plain(&case));
    }
}

/// One line for each batch: the inputs and the queue of each task.
fn table() -> String {
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let mut text = String::from("me;num;den;slack;asleep;stuck;lengths;homes;chosen\n");
    let row = |items: Vec<String>| items.join(" ");
    for round in 0..300 {
        let workers = [2, 3, 8, 12][round % 4];
        let case = random.case(workers, 24, [6, 30, 400][round % 3]);
        let flags =
            |bits: &[bool]| row(bits.iter().map(|&bit| u8::from(bit).to_string()).collect());
        let Limits { num, den, slack } = case.limits;
        writeln!(
            text,
            "{};{num};{den};{slack};{};{};{};{};{}",
            case.me,
            flags(&case.asleep),
            flags(&case.stuck),
            row(case.lengths.iter().map(u32::to_string).collect()),
            row(case
                .homes
                .iter()
                .map(|home| home.map_or("-".into(), |home| home.to_string()))
                .collect()),
            row(place(&case).iter().map(usize::to_string).collect()),
        )
        .unwrap();
    }
    text
}

#[test]
#[cfg(not(miri))]
fn the_table_for_the_model_is_up_to_date() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../perf/queue_choice.csv");
    if std::env::var_os("RITSU_WRITE_TABLE").is_some() {
        std::fs::write(path, table()).unwrap();
    }
    assert!(
        std::fs::read_to_string(path).unwrap() == table(),
        "write perf/queue_choice.csv again"
    );
}
