// These decisions are expanded in both the driver and the executable proof.
macro_rules! file_policy {
    ($wrapper:ident) => {
        $wrapper! {
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub enum Policy {
                /// Try native setup once. Fall back only on known unavailable setup.
                Auto,
                /// Require a working Linux ring.
                Native,
                /// Use a bounded set of blocking workers.
                Blocking,
                /// Defer file operations until the owner explicitly steps them.
                Manual,
            }

            #[derive(Clone, Copy)]
            pub(crate) enum Dispatch { Cancelled, Empty, Read, Write }

            fn fallback(policy: Policy, unavailable: bool) -> bool {
                match policy {
                    Policy::Auto => unavailable,
                    _ => false,
                }
            }

            pub(crate) fn dispatch(started: bool, length: usize, write: bool) -> Dispatch {
                if !started {
                    Dispatch::Cancelled
                } else if length == 0 {
                    Dispatch::Empty
                } else if write {
                    Dispatch::Write
                } else {
                    Dispatch::Read
                }
            }
        }
    };
}
