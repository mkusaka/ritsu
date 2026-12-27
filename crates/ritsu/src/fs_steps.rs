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
macro_rules! cursor_release {
    ($emit:ident) => {
        $emit! {
            fn release_cursor<F,P,T>(file:F,permit:P,output:T)->T {
                drop(file);
                drop(permit);
                output
            }
        }
    };
}
#[allow(unused_macros)]
macro_rules! cursor_lease {
    () => {
        macro_rules! emit_release { ($item:item) => {$item}; }
        cursor_release!(emit_release);
        macro_rules! emit_lease { ($structure:item $implementation:item) => {$structure $implementation}; }
        cursor_lease!(emit_lease);
    };
    ($emit:ident) => {
        $emit! {
            struct CursorLease<F,P> {
                file:F,
                permit:P,
            }
            impl<F,P> CursorLease<F,P> {
                fn execute<T>(self, operation: impl FnOnce(&F)->T)->T {
                    let output = operation(&self.file);
                    release_cursor(self.file,self.permit,output)
                }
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

// IoSlice and IoSliceMut encode each segment length in 32 bits on Windows.
#[allow(unused_macros)]
macro_rules! cursor_extent {
    ($emit:ident) => {
        $emit! {
            fn vector_extent(parts:&[Vec<u8>],cap:usize)->Option<usize> {
                let mut i=0usize;
                let mut total=Some(0usize);
                while i<parts.len() {
                    let n=parts[i].len();
                    if let Some(prev)=total {
                        total=if n>cap || n>usize::MAX-prev {None} else {Some(prev+n)};
                    }
                    i+=1;
                }
                total
            }
        }
    };
}
