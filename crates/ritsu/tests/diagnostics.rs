#![cfg(feature = "diagnostics")]

use ritsu::{coop, diagnostics::snapshot, LocalExecutor};

// An isolated test process keeps process-wide deltas deterministic.
#[test]
fn records_poll_pressure_and_ticket_reuse() {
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
    #[cfg(target_has_atomic = "64")]
    {
        use ritsu::ticket_executor::TicketExecutor;
        let mut owner = TicketExecutor::with_capacity(1);
        for _ in 0..2 {
            drop(
                owner
                    .try_spawn(async { coop::yield_now().await })
                    .ok()
                    .unwrap(),
            );
            owner.run();
        }
        let final_counts = snapshot();
        assert_eq!(final_counts.polls - after.polls, 4);
        assert_eq!(final_counts.ticket_posts - after.ticket_posts, 4);
        assert_eq!(final_counts.signal_reuses - after.signal_reuses, 1);
        assert_eq!(
            final_counts.ticket_retirements - after.ticket_retirements,
            2
        );
    }
}
