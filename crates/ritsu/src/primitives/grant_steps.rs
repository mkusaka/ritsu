// The ticket is both a queue key and the cancellation right. While it
// remains live, absence from the map means a grant has been selected.
macro_rules! grant_steps {
    ($emit:ident) => {
        $emit! {
            fn subscribe<W>(queue: &mut BTreeMap<u128,W>, next: &mut u128, ticket: &mut Option<u128>, observer: W) {
                assert!(ticket.is_none());
                *ticket = Some(book(queue, next, observer));
            }

            fn abandon<W>(queue: &mut BTreeMap<u128,W>, ticket: &mut Option<u128>) -> (Option<W>, bool) {
                match ticket.take() {
                    None => (None, false),
                    Some(id) => {
                        let removed = withdraw(queue, id);
                        let transfer = forward(removed.is_some());
                        (removed, transfer)
                    }
                }
            }
        }
    };
}
