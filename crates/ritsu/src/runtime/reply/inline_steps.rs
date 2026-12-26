macro_rules! inline_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn settle_inline<C,R>(credit: &mut Option<C>, outcome: Option<R>) -> Option<(C,R)> {
                match outcome {
                    Some(value) => Some((credit.take().unwrap(), value)),
                    None => None,
                }
            }
        }
    };
}
