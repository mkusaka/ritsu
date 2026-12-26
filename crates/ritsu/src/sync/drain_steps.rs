// The count includes one base reference, even while a writer owns it.
// Reader release follows physical Arc release. While draining, the gate
// permits at most one writer to have an observer.
macro_rules! drain_steps {
    ($emit:ident) => {
        $emit! {
            fn add_reader(references: &mut usize) {
                assert!(*references < usize::MAX);
                *references += 1;
            }
            fn finish_reader<W>(references: &mut usize, waiting: &mut Option<W>) -> Option<W> {
                assert!(*references > 1);
                *references -= 1;
                if exclusive(*references) { claim(waiting) } else { None }
            }
            fn wait_writer<W>(references: usize, waiting: &mut Option<W>, next: W) -> (bool,Option<W>) {
                if exclusive(references) {
                    (true, Some(next))
                } else {
                    (false, register(waiting, next))
                }
            }
            fn reserve<T>(slot: &mut Option<T>, references: usize) -> Option<T> {
                if exclusive(references) { withdraw(slot) } else { None }
            }
        }
    };
}
