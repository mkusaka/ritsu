macro_rules! empty_event_step {
    ($emit:ident) => {
        $emit! {
            fn empty_event<W>(head:&Head<W>,tail:&Tail<W>)->bool {
                head.is_none() && tail.is_empty()
            }
        }
    };
}
