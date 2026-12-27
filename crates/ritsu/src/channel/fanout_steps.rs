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

            // Bucket zero includes lagged cursors. Their exact loss remains
            // encoded in seen, so reporting lag never moves a bucket.
            fn frontier(revision:u64, retained:usize, seen:u64)->usize {
                let oldest = revision - retained as u64;
                if seen <= oldest { 0 } else { (seen - oldest) as usize }
            }

            fn add_readers(waiting:&mut usize,count:usize) {
                *waiting += count;
            }

            fn leave(waiting:&mut usize) {
                *waiting -= 1;
            }

            // Remove the front only when no reader needs it. Its trailing
            // reader count now belongs to the new front (possibly empty).
            fn release_front<T>(history:&mut VecDeque<(T,usize)>,waiting:&mut usize)->Option<T> {
                if *waiting != 0 { return None; }
                match history.pop_front() {
                    Some((value,next)) => {
                        *waiting = next;
                        Some(value)
                    }
                    None => None,
                }
            }

            // vstd specifies VecDeque::len but not VecDeque::is_empty.
            #[allow(clippy::len_zero)]
            fn release_prefix<T>(history:&mut VecDeque<(T,usize)>,waiting:&mut usize)->Vec<T> {
                let mut retired=Vec::new();
                while *waiting==0 && history.len()>0 {
                    retired.push(release_front(history,waiting).unwrap());
                }
                retired
            }

            fn append<T>(history:&mut VecDeque<T>,limit:usize,value:T)->Option<T> {
                let old=if history.len()==limit {history.pop_front()} else {None};
                history.push_back(value);
                old
            }
        }
    };
}
