use super::*;

/// Present core only: tasks that have started end before the others.
#[test]
fn pending_cleanup_returns_capacity_before_the_unstarted_batch() {
    end_with_three_tasks(true);
}
