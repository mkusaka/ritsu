macro_rules! count_steps {
    ($emit:ident) => {
        $emit! {
            fn increment(count: usize) -> Option<usize> {
                if count == 0 || count == usize::MAX { None } else { Some(count + 1) }
            }
            fn decrement(count: usize) -> Option<usize> {
                if count == 0 { None } else { Some(count - 1) }
            }
            fn release_right<T>(previous: usize, key: T) -> Option<T> {
                if previous == 1 { Some(key) } else { None }
            }
        }
    };
}
