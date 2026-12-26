macro_rules! window_steps {
    ($emit:ident) => {
        $emit! {
            fn window_start(initialized:usize,size:usize)->usize {
                initialized-size
            }
            fn exposed(bytes:&[u8],size:usize)->&[u8] {
                let start=window_start(bytes.len(),size);
                bytes.split_at(start).1
            }
            fn exposed_mut(bytes:&mut [u8],size:usize)->&mut [u8] {
                let start=window_start(bytes.len(),size);
                let (_,body)=bytes.split_at_mut(start);
                body
            }
        }
    };
}
