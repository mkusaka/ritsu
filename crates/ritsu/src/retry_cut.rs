// Evaluate the registration decision once and consume the operation
// exactly when granted. The caller holds its channel lock for both.
macro_rules! retry_cut {
    ($poll:expr, $commit:expr) => {{
        let (selected, retired) = $poll;
        let result = if selected { Some($commit) } else { None };
        (result, retired)
    }};
}
