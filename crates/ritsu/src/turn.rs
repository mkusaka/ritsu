// Never remove a task before polling a ready root. The root could return,
// unwind or call tick itself, leaving a previously removed signal stranded.
macro_rules! define_turn {
    ($wrapper:ident) => {
        $wrapper! {
            #[derive(Clone, Copy)]
            enum Turn { Park, Root, Task }

            fn choose(root: bool, nonempty: bool) -> Turn {
                if root {
                    Turn::Root
                } else if nonempty {
                    Turn::Task
                } else {
                    Turn::Park
                }
            }
        }
    };
}
