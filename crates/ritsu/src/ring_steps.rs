// A token is unique across the lifetime of one ring.
macro_rules! ring_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn claim_completion<T>(slot: &mut Option<T>, expected: u64, received: u64) -> Option<T> {
                if expected == received { slot.take() } else { None }
            }
        }
    };
}

// The queue has a single owner, no SQPOLL, and no more data submissions.
// A failed enter may have consumed a prefix. A malformed head must
// never authorize early reclamation.
macro_rules! recovery_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn consumed_prefix(total: usize, pending: usize) -> usize {
                if pending <= total { total - pending } else { total }
            }
            fn withdraw<T>(slot: &mut Option<T>, index: usize, consumed: usize) -> Option<T> {
                if index >= consumed { slot.take() } else { None }
            }
        }
    };
}

// No normal request uses the marker token. Only a successful final
// completion of our own drain can discharge missing individual CQEs.
macro_rules! fence_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn can_fence(total: usize, consumed: usize, pending: usize) -> bool {
                consumed == total && pending == 0
            }
            fn witnessed(armed: bool, token: u64, result: i32) -> bool {
                armed && token == u64::MAX && result == 0
            }
            fn after_drain<T>(slot: &mut Option<T>, confirmed: bool) -> Option<T> {
                if confirmed { slot.take() } else { None }
            }
        }
    };
}

// Never alias an earlier batch or the reserved IO_DRAIN user_data.
macro_rules! generation_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn data_tag(epoch:u64, index:usize) -> Option<u64> {
                if epoch >= u64::MAX / 256 || index >= 256 {
                    None
                } else {
                    Some(epoch * 256 + index as u64)
                }
            }
            fn data_index(tag:u64) -> usize { (tag % 256) as usize }
        }
    };
}

// Only the exclusive owner can create Queued, after publishing a NOP on
// an empty frozen SQ. Zero pending entries means the marker was consumed.
#[allow(unused_macros)]
macro_rules! marker_steps {
    ($emit:ident) => {
        $emit! {
            #[derive(Clone,Copy,PartialEq,Eq,Debug)]
            enum Marker { Absent, Queued, Armed }
            // Zero permanently disallows further replacement submissions.
            fn replacement_due(armed:bool, scans:&mut u8)->bool {
                if armed && *scans>0 {
                    *scans-=1;
                    *scans==0
                } else {
                    false
                }
            }
            // Absent requests a fresh NOP. Queued only retries its enter.
            fn backup_step<F:FnOnce(Marker)->Marker>(first:Marker,prior:Marker,scans:&mut u8,issue:F)->Marker {
                if replacement_due(matches!(first,Marker::Armed),scans) {
                    issue(Marker::Absent)
                } else if matches!(prior,Marker::Queued) {
                    issue(Marker::Queued)
                } else {
                    prior
                }
            }
            // Only the sole queued marker authorizes another enter.
            // Re-read the SQ even on an error, which may consume it.
            fn advance_marker<F:FnOnce()->usize>(prior:Marker,pending:usize,enter:F)->Marker {
                let state=marker_state(prior,pending);
                if !matches!(state,Marker::Queued) {
                    return state;
                }
                marker_state(state,enter())
            }
            fn marker_state(prior:Marker,pending:usize)->Marker {
                match prior {
                    Marker::Queued if pending==0 => Marker::Armed,
                    Marker::Queued if pending!=1 => Marker::Absent,
                    _ => prior,
                }
            }
        }
    };
}

// Only requests that survive preparation occupy a completion slot.
#[allow(unused_macros)]
macro_rules! stage_steps {
    ($emit:ident) => {
        $emit! {
            fn stage_one<T,F:FnOnce(u64)->Option<T>>(batch:&mut Vec<Option<T>>,epoch:u64,prepare:F)->bool {
                let Some(tag)=data_tag(epoch,batch.len()) else {return false;};
                if let Some(flight)=prepare(tag) {
                    batch.push(Some(flight));
                }
                true
            }
        }
    };
}

// Keep the descriptor and the non-Copy loan paired through the entire
// kernel-visible interval. Only terminal or unsubmitted flights thaw.
#[allow(unused_macros)]
macro_rules! flight_pair {
    ($emit:ident) => {
        $emit! {
            fn hold_pair<F,B>(file:F,buffer:B)->ManuallyDrop<(F,B)> {
                ManuallyDrop::new((file,buffer))
            }
            fn thaw_pair<F,B>(data:ManuallyDrop<(F,B)>)->(F,B) {
                ManuallyDrop::into_inner(data)
            }
        }
    };
}
