use hostpair::{judge, Arm, Plan, Sample, Verdict};
use std::time::Instant;

const PLAN: Plan = Plan {
    hosts: 10,
    rounds: 10,
    smaller_is_better: true,
    budget: 0.02,
};
const CASES: [(&str, f64, Verdict); 8] = [
    ("equal", 1.00, Verdict::Pass),
    ("loss-3", 1.03, Verdict::Loss),
    ("loss-15", 1.15, Verdict::Loss),
    ("loss-15-missing-host", 1.15, Verdict::Loss),
    ("saturated-client", 1.00, Verdict::Inconclusive),
    ("bimodal-controls", 1.00, Verdict::Inconclusive),
    ("one-bimodal-host", 1.00, Verdict::Pass),
    ("loss-3-wide-noise", 1.03, Verdict::Loss),
];

fn samples(plan: Plan, case: &str, plant: f64, mut seed: u64) -> Vec<Sample<'static>> {
    let mut jitter = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        2.0 * (seed >> 32) as f64 / u32::MAX as f64 - 1.0
    };
    let mut rows = Vec::new();
    for host in 1..=plan.hosts {
        if case == "loss-15-missing-host" && host == plan.hosts {
            continue;
        }
        let noise = if case == "loss-3-wide-noise" {
            4.0
        } else {
            1.0
        };
        let speed = 100.0 * (1.0 + 0.4 * jitter());
        let offset = 0.003 * jitter() * noise;
        for round in 1..=plan.rounds {
            let state = if round % 2 == 0 { 1.25 } else { 1.0 };
            let base = speed * state * (1.0 + 0.01 * jitter());
            let flip = if case == "bimodal-controls" || case == "one-bimodal-host" && host == 1 {
                if round % 2 == 0 {
                    1.10
                } else {
                    1.0 / 1.10
                }
            } else {
                1.0
            };
            let a = base * (1.0 + 0.004 * jitter() * noise);
            let repeat = base * flip * (1.0 + 0.004 * jitter() * noise);
            let b = base * plant * (1.0 + offset + 0.008 * jitter() * noise);
            for (arm, build, value) in [
                (Arm::Control, "a", Ok(a)),
                (Arm::Repeat, "a", Ok(repeat)),
                (
                    Arm::Candidate,
                    "b",
                    if case == "saturated-client" && round <= 3 {
                        Err("cpu")
                    } else {
                        Ok(b)
                    },
                ),
            ] {
                rows.push(Sample {
                    host,
                    round,
                    arm,
                    build,
                    value,
                });
            }
        }
    }
    rows
}

fn pooled(rows: &[Sample<'_>]) -> Verdict {
    let mean = |arm: Arm| {
        let values = rows
            .iter()
            .filter(|r| r.arm as usize == arm as usize)
            .filter_map(|r| r.value.ok());
        values.clone().sum::<f64>() / values.count() as f64
    };
    if mean(Arm::Candidate) / mean(Arm::Control) > 1.02 {
        Verdict::Loss
    } else {
        Verdict::Pass
    }
}

#[test]
fn planted_power() {
    println!(
        "round,case,pass,loss,inconclusive,false_pass,false_loss,mean_voting_hosts,analysis_ms"
    );
    for method in 0..3 {
        for (case, plant, expected) in CASES {
            let mut counts = [0; 3];
            let mut voters = 0;
            let mut elapsed = std::time::Duration::ZERO;
            for n in 0..200 {
                let mut rows = samples(PLAN, case, plant, 71 + n * 997);
                if method == 1 {
                    // Ablation only: a single control has no independent duplicate to check.
                    for arms in rows.as_chunks_mut::<3>().0 {
                        arms[1].value = arms[0].value;
                    }
                }
                let start = Instant::now();
                let verdict = if method == 0 {
                    pooled(&rows)
                } else {
                    let r = judge(PLAN, rows);
                    voters += r.losses + r.clean;
                    r.verdict
                };
                elapsed += start.elapsed();
                counts[match verdict {
                    Verdict::Pass => 0,
                    Verdict::Loss => 1,
                    Verdict::Inconclusive => 2,
                    Verdict::Invalid => panic!("fixture records must be well formed"),
                }] += 1;
            }
            let [pass, loss, inconclusive] = counts;
            let false_pass = if expected != Verdict::Pass { pass } else { 0 };
            let false_loss = if expected != Verdict::Loss { loss } else { 0 };
            println!("{method},{case},{pass},{loss},{inconclusive},{false_pass},{false_loss},{:.2},{:.2}", voters as f64 / 200.0, elapsed.as_secs_f64() * 1000.0);
            if method == 2 {
                match case {
                    "equal" | "one-bimodal-host" => assert_eq!(pass, 200),
                    "loss-3" => assert!(loss >= 180),
                    "loss-15" | "loss-15-missing-host" => assert!(loss >= 198 && pass == 0),
                    "bimodal-controls" | "saturated-client" => assert_eq!(inconclusive, 200),
                    _ => assert_eq!(pass, 0),
                }
            }
        }
    }
    let control = (5..=10)
        .map(|hosts| {
            let plan = Plan { hosts, ..PLAN };
            let calls = (0..200)
                .filter(|n| {
                    judge(plan, samples(plan, "loss-3", 1.03, 71 + n * 997)).verdict
                        == Verdict::Loss
                })
                .count();
            (hosts, calls)
        })
        .collect::<Vec<_>>();
    println!("loss-3 host sweep (hosts, calls out of 200): {control:?}");
}

#[test]
fn accounting_and_invalid_records() {
    let mut rows = samples(PLAN, "saturated-client", 1.0, 123);
    let report = judge(PLAN, rows.iter().copied());
    assert_eq!(report.hosts[0].matched, 7);
    assert_eq!(report.hosts[0].rejected, 3);
    assert_eq!(report.hosts[0].reasons["cpu"], 3);
    rows.push(rows[0]);
    assert_eq!(
        judge(PLAN, rows.iter().copied()).error,
        Some("duplicate sample")
    );
    rows.pop();
    rows[1].build = "not-a";
    assert_eq!(judge(PLAN, rows).verdict, Verdict::Invalid);
    assert_eq!(judge(PLAN, []).hosts[9].missing, 10);
}

#[test]
fn higher_is_better_and_exact_budget_passes() {
    let mut rows = samples(PLAN, "equal", 1.0, 15);
    for arms in rows.as_chunks_mut::<3>().0 {
        arms[0].value = Ok(100.0);
        arms[1].value = Ok(100.0);
        arms[2].value = Ok(102.0);
    }
    assert_eq!(judge(PLAN, rows.iter().copied()).verdict, Verdict::Pass);
    for arms in rows.as_chunks_mut::<3>().0 {
        arms[2].value = Ok(87.0);
    }
    assert_eq!(
        judge(
            Plan {
                smaller_is_better: false,
                ..PLAN
            },
            rows
        )
        .verdict,
        Verdict::Loss
    );
}
