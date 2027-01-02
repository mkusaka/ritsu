use criterion::Criterion;
use hostpair_reference_trials::{batches, work};
use std::{env, time::Duration};

fn main() {
    let mut c = Criterion::default()
        .warm_up_time(Duration::from_millis(250))
        .measurement_time(Duration::from_secs(1))
        .sample_size(30)
        .noise_threshold(0.02)
        .configure_from_args();
    let selected = env::var("PLANT").ok();
    let mut group = c.benchmark_group("same-binary");
    for kind in ["equal", "loss3", "loss15", "bimodal"] {
        group.bench_function(kind, |b| {
            b.iter(|| work(batches(if selected.is_some() { kind } else { "equal" })))
        });
    }
    group.finish();
    c.final_summary();
}
