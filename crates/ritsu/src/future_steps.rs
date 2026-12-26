macro_rules! window_steps {
    ($wrap:ident) => {
        $wrap! {
            fn store_result<T>(slot:&mut Option<T>,value:T)->bool {
                if slot.is_some(){return false;}
                *slot=Some(value);
                true
            }
        }
    };
}
