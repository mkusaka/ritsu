macro_rules! cursor_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn advance(begin:usize,end:usize,n:usize)->Option<usize>{
                if begin<=end && n<=end-begin { Some(begin+n) } else { None }
            }
        }
    };
}
