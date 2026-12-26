// Shared by owner pop, thief removal and the Verus index proof.
macro_rules! admission_steps {
    ($emit:ident) => {
        $emit! {
            fn after_removal(remaining: usize, newest: usize, removed: usize, older: usize) -> usize {
                if remaining == 0 { usize::MAX }
                else if removed == newest { older }
                else { newest }
            }
        }
    };
}
