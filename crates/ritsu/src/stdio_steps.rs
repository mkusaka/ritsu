#[cfg_attr(verus_only, verus_verify)]
enum InputAction {
    Bytes(usize),
    Terminal,
    Start,
    Wait,
}

// What a read does with the bytes from `start` to `len` that are there.
#[cfg_attr(verus_only, verus_spec(out =>
    requires start <= len, space > 0,
    ensures match out {
        InputAction::Bytes(n) => 0 < n <= space && start + n <= len && (n == space || start + n == len),
        InputAction::Terminal => start == len && terminal,
        InputAction::Start => start == len && !terminal && !reading,
        InputAction::Wait => start == len && !terminal && reading,
    },
))]
fn input_action(
    start: usize,
    len: usize,
    space: usize,
    terminal: bool,
    reading: bool,
) -> InputAction {
    if start < len {
        let left = len - start;
        InputAction::Bytes(if left < space { left } else { space })
    } else if terminal {
        InputAction::Terminal
    } else if reading {
        InputAction::Wait
    } else {
        InputAction::Start
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures match result {
    Ok(n) => out.0 == n && out.1 == if n == 0 { Some(Ok(())) } else { None },
    Err(error) => out.0 == 0 && out.1 == Some(Err(error)),
}))]
fn input_result<E>(result: Result<usize, E>) -> (usize, Option<Result<(), E>>) {
    match result {
        Ok(0) => (0, Some(Ok(()))),
        Ok(n) => (n, None),
        Err(error) => (0, Some(Err(error))),
    }
}
