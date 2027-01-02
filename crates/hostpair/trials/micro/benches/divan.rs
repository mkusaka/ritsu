use hostpair_reference_trials::{batches, work};

#[divan::bench(args = ["equal", "loss3", "loss15", "fast", "slow", "bimodal"])]
fn plant(kind: &str) -> usize {
    work(batches(kind))
}

fn main() {
    divan::main();
}
