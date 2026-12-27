// Reserve exactly one contiguous prefix. The caller copies the prefix
// while holding the same lock, before exposing the new cursors.
macro_rules! pipe_steps {
    ($emit:ident) => {
        $emit! {
            #[derive(Clone,Copy,Debug,PartialEq,Eq)]
            enum Step { Wait, Yield, Closed, Prefix(usize,usize) }
            fn prefix(cap:usize, head:&mut usize, used:&mut usize, write:bool, closed:bool, request:usize, exhausted:bool)->Step {
                let room=if write {cap-*used} else {*used};
                if request!=0 && !closed && room==0 {return Step::Wait;}
                if exhausted {return Step::Yield;}
                if request==0 {return Step::Prefix(0,0);}
                if closed && (write || *used==0) {return Step::Closed;}
                let offset=if !write {*head}
                    else if *used>=cap-*head {*used-(cap-*head)}
                    else {*head+*used};
                let limit=if request<room {request} else {room};
                let n=if limit<cap-offset {limit} else {cap-offset};
                if write {*used+=n;} else {
                    *used-=n;
                    *head=if offset+n==cap {0} else {offset+n};
                }
                Step::Prefix(offset,n)
            }
        }
    };
}
