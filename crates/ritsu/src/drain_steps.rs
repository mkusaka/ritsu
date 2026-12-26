// Only the frozen prefix is visible here. Consume and account for a
// missing reply in the same pass, even if other CQEs left holes.
macro_rules! retire_steps {
    ($emit:ident) => {
        $emit! {
            fn retire_prefix<T,F:Fn(T)>(slots:&mut [Option<T>],confirmed:bool,release:F)->usize {
                if !confirmed {return 0;}
                let mut i=0usize;
                let mut retired=0usize;
                while i<slots.len() {
                    if let Some(value)=after_drain(&mut slots[i],confirmed) {
                        release(value);
                        retired+=1;
                    }
                    i+=1;
                }
                retired
            }
        }
    };
}
