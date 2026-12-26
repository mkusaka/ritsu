macro_rules! return_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn apply_returns(live: &mut usize, count: usize) {
                if count == 1 {
                    let _ = release_live(live, None);
                } else {
                    *live -= count;
                }
            }
        }
    };
}
