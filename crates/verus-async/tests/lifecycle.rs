use verus_async::{apply, step, Effect, Event, State};

#[test]
fn transition_matrix() {
    use Effect::{Complete, Drop, Enqueue, None, Poll};
    use Event::{Begin, Cancel, Pending, Ready, Wake};
    use State::{Cancelling, Idle, Notified, Queued, Running, Terminal};

    let states = [Idle, Queued, Running, Notified, Cancelling, Terminal];
    for state in states {
        for event in [Wake, Begin, Pending, Ready, Cancel] {
            let (next, effect, publish) = apply(state, event);
            assert_eq!((next, effect), step(state, event));
            assert_eq!(
                publish,
                (state == Idle && matches!(event, Wake | Cancel))
                    || (state == Notified && event == Pending)
            );
            assert_eq!(effect == Poll, state == Queued && event == Begin);
            assert_eq!(
                effect == Enqueue,
                (state == Idle && event == Wake) || (state == Notified && event == Pending)
            );
            assert_eq!(
                matches!(effect, Drop | Complete),
                next == Terminal && state != Terminal
            );
            if state == Terminal {
                assert_eq!((next, effect), (Terminal, None));
            }
            if matches!(state, Running | Notified | Cancelling) && !matches!(event, Pending | Ready)
            {
                assert!(matches!(next, Running | Notified | Cancelling));
                assert_eq!(effect, None);
            }
        }
    }
}

#[test]
fn wake_before_or_after_pending_owes_one_enqueue() {
    for (first, second) in [(Event::Wake, Event::Pending), (Event::Pending, Event::Wake)] {
        let (state, effect) = step(State::Running, first);
        assert_eq!(effect, Effect::None);
        assert_eq!(step(state, second), (State::Queued, Effect::Enqueue));
        assert_eq!(
            step(State::Queued, Event::Wake),
            (State::Queued, Effect::None)
        );
    }
}

#[test]
fn cancellation_waits_for_the_poll_result() {
    for state in [State::Running, State::Notified, State::Cancelling] {
        let (next, effect) = step(state, Event::Cancel);
        assert_eq!((next, effect), (State::Cancelling, Effect::None));
        assert_eq!(step(next, Event::Pending), (State::Terminal, Effect::Drop));
        assert_eq!(
            step(next, Event::Ready),
            (State::Terminal, Effect::Complete)
        );
    }
}
