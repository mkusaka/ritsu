// Share exact staged read bounds with Verus. The worker owns a descriptor
// reference and a serial permit, in that drop order, through normal and
// unwinding paths. The same lease is exercised with Loom resources.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out <= length, out <= 65536, length <= 65536 ==> out == length, length > 65536 ==> out == 65536))]
fn limit(length: usize) -> usize {
    if length <= 65536 {
        length
    } else {
        65536
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == if count <= requested { Some(count) } else { None }))]
fn check_count(requested: usize, count: usize) -> Option<usize> {
    if count <= requested {
        Some(count)
    } else {
        None
    }
}

// Preserve the loan even on a short operation or a syscall error.
#[cfg_attr(verus_only, verus_spec(out => ensures out.0 == owner, out.1 == match result {
    Ok(n) => Ok(if n <= requested { Some(n) } else { None }),
    Err(error) => Err(error),
}))]
fn finish_cursor<B, E>(
    owner: B,
    requested: usize,
    result: Result<usize, E>,
) -> (B, Result<Option<usize>, E>) {
    let count = match result {
        Ok(n) => Ok(check_count(requested, n)),
        Err(error) => Err(error),
    };
    (owner, count)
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
