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

#[allow(unused_macros)]
macro_rules! gate_orders {
    ($emit:ident) => {
        $emit! { Acquire, AcqRel, Acquire }
    };
}

#[allow(unused_macros)]
macro_rules! gate_retry {
    ($emit:ident) => {
        $emit! {
            fn retry_phase(phase:&mut u8, result:Result<u8,u8>)->bool {
                match result {
                    Ok(_) => true,
                    Err(actual) => { *phase=actual; false }
                }
            }
        }
    };
}

#[allow(unused_macros)]
macro_rules! gate_loop {
    ($emit:ident) => {
        $emit! {
            fn apply(&self,action:Action)->bool {
                let mut before=self.state.load(LOAD);
                while let Some(next)=transition(before,action) {
                    let attempt=self.state.compare_exchange(before,next,SUCCESS,FAILURE);
                    if retry_phase(&mut before,attempt) {
                        return true;
                    }
                }
                false
            }
        }
    };
}
