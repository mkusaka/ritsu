// The queue lock is held across all three operations. The first seal
// transfers both observer batches. A later receiver destructor may
// still own an undrained suffix, independently of notification.
macro_rules! close_channel {
    ($seal:expr, $readers:expr, $writers:expr) => {{
        let (changed, discarded) = $seal;
        let batch = if changed {
            Some(($readers, $writers))
        } else {
            None
        };
        (batch, discarded)
    }};
}
