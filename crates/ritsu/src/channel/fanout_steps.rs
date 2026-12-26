macro_rules! fanout_steps {
    ($emit:ident) => {
        $emit! {
            #[derive(Debug, PartialEq, Eq)]
            enum Position { Wait, Closed, Lagged(u64), Index(usize) }

            fn locate(revision:u64, retained:usize, closed:bool, seen:&mut u64) -> Position {
                let oldest = revision - retained as u64;
                if *seen < oldest {
                    let lost = oldest - *seen;
                    *seen = oldest;
                    Position::Lagged(lost)
                } else if *seen < revision {
                    let index = (*seen - oldest) as usize;
                    *seen += 1;
                    Position::Index(index)
                } else if closed {
                    Position::Closed
                } else {
                    Position::Wait
                }
            }

            fn append<T>(history:&mut VecDeque<T>,limit:usize,value:T)->Option<T> {
                let old=if history.len()==limit {history.pop_front()} else {None};
                history.push_back(value);
                old
            }
        }
    };
}
