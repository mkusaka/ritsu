macro_rules! pool_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn checkout<T>(pool:&mut Vec<T>)->Option<T>{pool.pop()}
            fn recycle<T>(pool:&mut Vec<T>, buffer:T) { pool.push(buffer); }
        }
    };
}

// Shared with the refinement client. Keep the loop independent of the
// cache mutex and include initialized alignment padding.
macro_rules! clear_steps {
    ($emit:ident) => {
        $emit! {
            fn clear_bytes(bytes: &mut [u8]) {
                let mut i = 0usize;
                while i < bytes.len() {
                    bytes[i] = 0;
                    i += 1;
                }
            }
        }
    };
}
