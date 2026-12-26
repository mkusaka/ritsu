// These functions are shared by the production owner and the E2E witness.
// The caller supplies queue exclusion and the allocation identity check.
macro_rules! dispatch_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn enqueue_task<T>(tasks: &mut VecDeque<T>, signal: T) {
                tasks.push_back(signal);
            }

            fn next_turn<T>(root: bool, tasks: &mut VecDeque<T>) -> (Turn, Option<T>) {
                let turn = self::choose(root, !matches!(tasks.len(), 0));
                let signal = match turn {
                    Turn::Task => tasks.pop_front(),
                    _ => None,
                };
                (turn, signal)
            }

            fn take_job<T>(slot: &mut Option<T>, same: bool) -> Option<T> {
                if same { slot.take() } else { None }
            }

            fn finish_pending<T>(slot: &mut Option<T>, job: T, effect: Effect) -> Option<T> {
                match effect {
                    Effect::Drop => Some(job),
                    _ => {
                        *slot = Some(job);
                        None
                    }
                }
            }

            fn release_index<T>(slot: &Option<T>, free: &mut Vec<usize>, id: usize) {
                if slot.is_none() {
                    free.push(id);
                }
            }
        }
    };
}
