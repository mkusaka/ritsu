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
