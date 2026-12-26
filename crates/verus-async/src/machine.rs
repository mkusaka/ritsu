// Expand the same transition table as a Rust const fn or a Verus spec fn.
macro_rules! define_machine {
    ($wrapper:ident, [$($mode:tt)*]) => {
        $wrapper! {
            /// Logical state of a single task.
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub enum State {
                /// Waiting for a notification.
                Idle,
                /// A runnable exists or its publication is owed.
                Queued,
                /// A worker is polling the future.
                Running,
                /// A wake arrived during a poll.
                Notified,
                /// Finish the current poll before dropping the future.
                Cancelling,
                /// No further poll may begin.
                Terminal,
            }

            /// Input at a serialized transition point.
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub enum Event {
                /// A waker was invoked.
                Wake,
                /// A worker claims the queued task for a poll.
                Begin,
                /// The poll returned without a result.
                Pending,
                /// The poll returned a result.
                Ready,
                /// Cancellation was requested.
                Cancel,
            }

            /// Action owed by the caller after recording the new state.
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub enum Effect {
                /// Nothing to do.
                None,
                /// Publish one queue entry for the task.
                Enqueue,
                /// Poll the future.
                Poll,
                /// Drop the future without a result.
                Drop,
                /// Publish the result.
                Complete,
            }

            /// Coalesce wakes. A result from an in-flight poll wins over cancellation.
            /// Stale events are ignored. The caller pairs each poll with its own return.
            pub $($mode)* fn step(state: State, event: Event) -> (State, Effect) {
                match (state, event) {
                    (State::Idle, Event::Wake) => (State::Queued, Effect::Enqueue),
                    (State::Running, Event::Wake) => (State::Notified, Effect::None),
                    (State::Queued, Event::Begin) => (State::Running, Effect::Poll),
                    (State::Running, Event::Pending) => (State::Idle, Effect::None),
                    (State::Notified, Event::Pending) => (State::Queued, Effect::Enqueue),
                    (State::Cancelling, Event::Pending) => (State::Terminal, Effect::Drop),
                    (State::Running, Event::Ready) => (State::Terminal, Effect::Complete),
                    (State::Notified, Event::Ready) => (State::Terminal, Effect::Complete),
                    (State::Cancelling, Event::Ready) => (State::Terminal, Effect::Complete),
                    (State::Idle, Event::Cancel) => (State::Terminal, Effect::Drop),
                    (State::Queued, Event::Cancel) => (State::Terminal, Effect::Drop),
                    (State::Running, Event::Cancel) => (State::Cancelling, Effect::None),
                    (State::Notified, Event::Cancel) => (State::Cancelling, Effect::None),
                    _ => (state, Effect::None),
                }
            }

            /// Return the transition and whether to publish one queue entry.
            /// Idle cancellation needs a cleanup entry. Queued cancellation reuses
            /// the pending entry, even when a worker has already popped it.
            pub $($mode)* fn apply(state: State, event: Event) -> (State, Effect, bool) {
                let (next, effect) = step(state, event);
                let enqueue = matches!(
                    (state, effect),
                    (_, Effect::Enqueue) | (State::Idle, Effect::Drop)
                );
                (next, effect, enqueue)
            }

            /// Retire a job on the owner, including unwind and executor teardown.
            pub $($mode)* fn retire(state: State) -> State {
                step(step(state, Event::Cancel).0, Event::Pending).0
            }
        }
    };
}
