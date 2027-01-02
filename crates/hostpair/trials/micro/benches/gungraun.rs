use gungraun::{
    library_benchmark, library_benchmark_group, main, Callgrind, EventKind, LibraryBenchmarkConfig,
};
use hostpair_reference_trials::{batches, work};

fn setup() -> usize {
    batches(&std::env::var("PLANT").unwrap_or_else(|_| "equal".into()))
}

#[library_benchmark(setup = setup)]
fn plant(iterations: usize) -> usize {
    work(iterations)
}

library_benchmark_group!(name = plants; benchmarks = plant);
main!(config = LibraryBenchmarkConfig::default().env_clear(false)
    .tool(Callgrind::default().soft_limits([(EventKind::Ir, 2.0)]));
    library_benchmark_groups = plants);
