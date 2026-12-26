// The caller catches each observer independently and isolates disposal
// of secondary failures. No return from the callback ends traversal.
macro_rules! visit_steps {
    ($emit:ident) => {
        $emit! {
            #[inline]
            fn visit_all<T,F>(items:impl IntoIterator<Item=T>,
                mut run:impl FnMut(T)->Option<(F,bool)>,mut dispose:impl FnMut(F))->Option<F> {
                let mut first=None;
                for item in items {
                    let fault=run(item);
                    if let Some((payload,unwinding))=fault {
                        if let Some(later)=retain_failure(&mut first,payload,unwinding) {
                            dispose(later);
                        }
                    }
                }
                first
            }
        }
    };
}
