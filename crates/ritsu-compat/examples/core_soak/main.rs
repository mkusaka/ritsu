//! Mixed load on a task core for hours. After each round everything has to be back at its start.
//!
//! ```sh
//! cargo run --release -p ritsu-compat --all-features --features ritsu-core-proto/diagnostics \
//!     --example core_soak -- spread=home seconds=60
//! ```
//!
//! | Argument | Default | |
//! | --- | --- | --- |
//! | `core` | `moving` | `moving` is the new core, `fixed` the present one of `ritsu` |
//! | `spread` | `own` | `own`, `shortest` or `home`, for the new core |
//! | `seconds`, `workers`, `clients` | 60, 4, 64 | |
//! | `seed` | From the clock | The program prints it. The same seed gives the same work, but not the same order |
//! | `plant` | | `memory`, `task` or `wake`: a fault that the program has to notice |
//!
//! It ends with 1 if something is left after a round or if memory grows, and with 2 if nothing
//! goes on. In both cases it prints what the runtime holds and what waits. See docs/core-soak.md.
#[path = "../../../ritsu-tls/tests/common/mod.rs"]
#[allow(clippy::duplicate_mod)]
mod tls;
mod watch;

/// The load is compiled once for each core.
mod moving {
    pub mod core;
    #[path = "../load.rs"]
    pub mod load;
}
mod fixed {
    pub mod core;
    #[path = "../load.rs"]
    #[allow(clippy::duplicate_mod)]
    pub mod load;
}

use std::{
    collections::HashMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// What the command line says.
#[derive(Clone, Debug)]
pub struct Options {
    pub spread: String,
    pub time: Duration,
    pub workers: usize,
    pub clients: usize,
    pub seed: u64,
    pub plant: String,
}

fn main() {
    let mut words: HashMap<String, String> = std::env::args()
        .skip(1)
        .map(|word| {
            let (name, value) = word.split_once('=').expect("arguments are name=value");
            (name.to_owned(), value.to_owned())
        })
        .collect();
    let mut take = |name: &str, default: &str| words.remove(name).unwrap_or(default.to_owned());
    let core = take("core", "moving");
    let clock = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let options = Options {
        spread: take("spread", "own"),
        time: Duration::from_secs(take("seconds", "60").parse().unwrap()),
        workers: take("workers", "4").parse().unwrap(),
        clients: take("clients", "64").parse().unwrap(),
        seed: take("seed", &clock.as_micros().to_string())
            .parse()
            .unwrap(),
        plant: take("plant", ""),
    };
    assert!(words.is_empty(), "unknown arguments: {words:?}");
    println!("core={core} {options:?}");
    match core.as_str() {
        "moving" => moving::load::run(&options),
        "fixed" => fixed::load::run(&options),
        _ => panic!("core is moving or fixed"),
    }
}
