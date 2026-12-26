macro_rules! timer_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn new_stamp(previous:u64)->Option<u64>{
                if previous==u64::MAX {None} else {Some(previous+1)}
            }
            fn unregister<T>(key:&mut Option<T>)->Option<T>{key.take()}
        }
    };
}
