//! Run a fuzz target without a fuzzer: its stored inputs, then changed copies.
//! The user names the generator of ritsu-check as the module rng.
use super::rng::Rng;

/// Shows an input only if a property fails.
struct Case<'a>(&'a str, &'a [u8]);
impl Drop for Case<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("Failed for {}: {:?}", self.0, self.1);
        }
    }
}

/// Call this with every input in /fuzz/corpus/NAME, then with `cases` inputs
/// made from them. The same seed makes the same inputs.
pub fn replay(name: &str, cases: usize, mut run: impl FnMut(&[u8])) {
    let mut run = |label: &str, data: &[u8]| {
        let _shown = Case(label, data);
        run(data);
    };
    let corpus = format!("{}/../../fuzz/corpus/{name}", env!("CARGO_MANIFEST_DIR"));
    let mut paths: Vec<_> = std::fs::read_dir(corpus)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no stored input for {name}");
    let mut seeds = Vec::new();
    for path in paths {
        seeds.push(std::fs::read(&path).unwrap());
        run(&path.display().to_string(), seeds.last().unwrap());
    }
    let mut rng = Rng::new(1);
    for case in 0..cases {
        let mut data = seeds[rng.below(seeds.len())].clone();
        for _ in 0..1 + rng.below(6) {
            let at = rng.below(data.len() + 1);
            let end = at + rng.below((data.len() - at).min(32) + 1);
            match rng.below(5) {
                0 => data.truncate(at),
                1 => drop(data.drain(at..end)),
                2 => {
                    let other = &seeds[rng.below(seeds.len())];
                    let from = rng.below(other.len() + 1);
                    let to = from + rng.below((other.len() - from).min(64) + 1);
                    data.splice(at..end, other[from..to].iter().copied());
                }
                3 => {
                    let noise: Vec<u8> = (0..rng.below(9)).map(|_| rng.bits() as u8).collect();
                    data.splice(at..at, noise);
                }
                _ if at < data.len() => data[at] ^= 1 << rng.below(8),
                _ => (),
            }
        }
        run(&format!("case {case}"), &data);
    }
}
