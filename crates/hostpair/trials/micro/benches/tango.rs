use hostpair_reference_trials::{batches, work};
use tango_bench::{benchmark_fn, tango_benchmarks, IntoBenchmarks};

fn trials() -> impl IntoBenchmarks {
    let kinds = ["equal", "loss3", "loss15", "bimodal"];
    kinds
        .into_iter()
        .flat_map(|kind| {
            [
                benchmark_fn(format!("a/{kind}"), |b| b.iter(|| work(1_000))),
                benchmark_fn(format!("b/{kind}"), move |b| {
                    b.iter(move || work(batches(kind)))
                }),
            ]
        })
        .collect::<Vec<_>>()
}
tango_benchmarks!(trials());
