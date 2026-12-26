// Share exact staged read bounds with Verus. The worker owns a descriptor
// reference and a serial permit, in that drop order, through normal and
// unwinding paths. The same lease is exercised with Loom resources.
macro_rules! cursor_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn limit(length: usize) -> usize {
                if length <= 65536 { length } else { 65536 }
            }
            fn check_count(requested: usize, count: usize) -> Option<usize> {
                if count <= requested { Some(count) } else { None }
            }
        }
    };
}
#[allow(unused_macros)]
macro_rules! cursor_lease {
    () => {
        struct CursorLease<F,P> {
            file:F,
            permit:P,
        }
        impl<F,P> CursorLease<F,P> {
            fn execute<T>(self, operation: impl FnOnce(&F)->T)->T {
                let output = operation(&self.file);
                drop(self.file);
                drop(self.permit);
                output
            }
        }
    }
}

// Preserve the loan even on a short operation or a syscall error.
macro_rules! cursor_result {
    ($emit:ident) => {
        $emit! {
            fn finish_cursor<B,E>(owner:B,requested:usize,result:Result<usize,E>)->(B,Result<Option<usize>,E>){
                let count=match result {
                    Ok(n)=>Ok(check_count(requested,n)),
                    Err(error)=>Err(error),
                };
                (owner,count)
            }
        }
    };
}
