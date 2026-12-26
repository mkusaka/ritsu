macro_rules! transfer_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn commit_count(position:&mut usize,len:usize,count:usize)->bool {
                if count==0 {return false;}
                match advance(*position,len,count) {
                    Some(next)=>{*position=next;true}
                    None=>false,
                }
            }
        }
    };
}
