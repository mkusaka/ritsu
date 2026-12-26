// Only the single parking owner may consume. An initial fetch_sub(1)
// maps SIGNAL to IDLE and wraps IDLE to WAITING in one atomic cut.
macro_rules! park_steps {
    ($emit:ident) => {
        $emit! {
            const IDLE:u8=0;
            const SIGNAL:u8=1;
            const WAITING:u8=u8::MAX;

            fn consumed(previous:u8)->bool { previous == SIGNAL }
            fn must_notify(previous:u8)->bool { previous == WAITING }
        }
    };
}
