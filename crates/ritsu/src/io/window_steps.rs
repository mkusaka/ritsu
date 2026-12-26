macro_rules! window_steps {
    ($emit:ident) => {
        $emit! {
            fn window_start(initialized:usize,size:usize)->usize {
                initialized-size
            }
        }
    };
}
