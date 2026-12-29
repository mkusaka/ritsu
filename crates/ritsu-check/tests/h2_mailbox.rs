//! Exercise the driver's slot transitions under Loom's mutex. Notification and
//! JoinSet are separate runtime contracts, not part of this model.
#[path = "../../ritsu-http/src/h2/slot.rs"]
mod slot;
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use slot::Slot;

#[test]
fn publication_reset_and_close_release_once() {
    loom::model(|| {
        let slot = Arc::new(Mutex::new(Slot::Empty));
        let child = slot.clone();
        let publisher = thread::spawn(move || {
            let rejected = child.lock().unwrap().publish(1).err().unwrap_or(0);
            let receipt = child.lock().unwrap().receipt();
            (rejected, receipt)
        });
        let peer = slot.clone();
        let reset = thread::spawn(move || peer.lock().unwrap().close());
        let selected = slot.lock().unwrap().take().unwrap_or(0);
        slot.lock().unwrap().flush();
        let closed = slot.lock().unwrap().close();
        let (rejected, receipt) = publisher.join().unwrap();
        let discarded = [reset.join().unwrap(), closed]
            .into_iter()
            .map(|s| match s {
                Slot::Ready(n) => n,
                _ => 0,
            })
            .sum::<usize>();
        assert_eq!(rejected + selected + discarded, 1);
        if receipt == Ok(true) {
            assert_eq!(selected, 1);
        }
        assert_eq!(slot.lock().unwrap().receipt(), Err(()));
    });
}
