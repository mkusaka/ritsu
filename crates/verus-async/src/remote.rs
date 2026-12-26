// Paired with join::Slot under one lock. The outer option means worker
// registration is open. Return displaced objects, including unused wakers.
macro_rules! remote_steps {
    ($wrapper:ident) => {
        $wrapper! {
            pub fn arm<W>(worker: &mut Option<Option<W>>, wake: W) -> (bool, Option<W>) {
                match worker {
                    Some(slot) => {
                        let mut previous = Some(wake);
                        std::mem::swap(slot, &mut previous);
                        (true, previous)
                    }
                    None => (false, Some(wake)),
                }
            }

            pub fn disarm<W>(worker: &mut Option<Option<W>>) -> Option<W> {
                match worker.take() {
                    Some(wake) => wake,
                    None => None,
                }
            }

            pub fn withdraw<R, W>(result: &mut Slot<R, W>) -> Slot<R, W> {
                let mut previous = Slot::Taken;
                std::mem::swap(result, &mut previous);
                previous
            }

            /// Withdraw the join and capture the worker signal under the same lock.
            pub fn withdraw_pair<B,R,W>(worker:&mut Option<Option<B>>,slot:&mut Slot<R,W>)
                -> (Option<B>,Slot<R,W>)
            {
                (disarm(worker),withdraw(slot))
            }

            /// Retire the worker signal before publishing. Return callbacks
            /// or rejected values for processing after releasing the lock.
            pub fn resolve_pair<B,R,W>(worker:&mut Option<Option<B>>,slot:&mut Slot<R,W>,value:R)
                -> (Option<B>,Result<Option<W>,R>)
            {
                (disarm(worker),finish(slot,value))
            }

            pub fn transfer_live(source: &mut usize, destination: &mut usize) {
                *source -= 1;
                *destination += 1;
            }

            pub fn release_live(live: &mut usize, capacity: Option<usize>) -> bool {
                let rescan = match capacity {
                    Some(n) => n == *live,
                    None => false,
                };
                *live -= 1;
                rescan
            }
        }
    };
}
