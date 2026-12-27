#![cfg(feature = "diagnostics")]

use ritsu::{coop, diagnostics::snapshot, LocalExecutor};

// An isolated test process keeps process-wide deltas deterministic.
#[test]
fn records_polls_and_both_kinds_of_yield() {
    let before = snapshot();
    LocalExecutor::new().run_until(async {
        for _ in 0..=coop::DEFAULT_BUDGET {
            coop::checkpoint().await;
        }
        coop::yield_now().await;
    });
    let after = snapshot();
    assert_eq!(after.polls - before.polls, 3);
    assert_eq!(after.budget_yields - before.budget_yields, 1);
    assert_eq!(after.explicit_yields - before.explicit_yields, 1);
}
