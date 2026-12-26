// The verifier checks the same successful-CAS and rejection decisions as Rust.
macro_rules! gate_transition {
    ($wrapper:ident) => {
        $wrapper! {
            #[derive(Clone, Copy)]
            enum Action { Start, Cancel, Finish, Lose }

            fn transition(before: u8, action: Action) -> Option<u8> {
                match action {
                    Action::Start if before == 0 => Some(1),
                    Action::Cancel if before == 0 => Some(2),
                    Action::Finish if before == 1 || before == 2 => Some(3),
                    Action::Lose if before <= 2 => Some(4),
                    _ => None,
                }
            }
        }
    };
}
