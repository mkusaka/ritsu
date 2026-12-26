// Only fill an empty head when the tree is also empty. A cancellation
// may leave a hole ahead of older registrations in the tree.
type Head<W> = Option<(u128, W)>;
type Tail<W> = BTreeMap<u128, W>;

macro_rules! inline_event_steps {
    ($emit:ident) => {
        $emit! {
            fn subscribe_event<W>(head:&mut Head<W>, tail:&mut Tail<W>, next:&mut u128, value:W) -> u128 {
                if head.is_none() && tail.is_empty() {
                    let id = *next;
                    *next = next_ticket(id).unwrap();
                    *head = Some((id,value));
                    id
                } else {
                    book(tail,next,value)
                }
            }
            fn refresh_event<W>(head:&mut Head<W>, tail:&mut Tail<W>, id:&mut u128, value:W) -> Result<W,W> {
                match head {
                    Some((ticket,stored)) => {
                        if *ticket == *id {
                            let mut prior = value;
                            std::mem::swap(stored,&mut prior);
                            Ok(prior)
                        } else {
                            poll_listener(tail,id,value)
                        }
                    }
                    None => poll_listener(tail,id,value),
                }
            }
            fn cancel_event<W>(head:&mut Head<W>, tail:&mut Tail<W>, id:u128) -> Option<W> {
                if matches!(&*head, Some((ticket,_)) if *ticket == id) {
                    Some(head.take().unwrap().1)
                } else {
                    withdraw(tail,id)
                }
            }
            fn select_event<W>(head:&mut Head<W>, tail:&mut Tail<W>) -> Head<W> {
                if head.is_some() { head.take() } else { extract(tail) }
            }
            fn detach_event<W>(head:&mut Head<W>, tail:&mut Tail<W>) -> (Head<W>,Tail<W>) {
                (head.take(), detach(tail))
            }
        }
    };
}
