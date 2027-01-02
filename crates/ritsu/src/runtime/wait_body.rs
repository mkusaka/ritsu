use super::{SpawnError, SpawnErrorKind};
use std::future::Future;

// The body lives in the map callback, not in the suspended seat future.
pub(super) fn wait_with_body<S, F, T>(
    seat: impl Future<Output = Result<S, SpawnErrorKind>>,
    body: F,
    submit: impl FnOnce(S, F) -> Result<T, SpawnError<F>>,
) -> impl Future<Output = Result<T, SpawnError<F>>> {
    crate::future::map(seat, move |seat| match seat {
        Ok(seat) => submit(seat, body),
        Err(kind) => Err(SpawnError::new(kind, body)),
    })
}

#[cfg(test)]
#[test]
fn waiting_for_a_seat_stores_the_body_once() {
    let bytes = [0u8; 1024];
    let body = async move {
        std::future::pending::<()>().await;
        bytes[1]
    };
    let wait = wait_with_body(
        std::future::pending::<Result<(), _>>(),
        body,
        |(), _| Ok(()),
    );
    assert!(std::mem::size_of_val(&wait) <= 1024 + 160);
}

#[cfg(all(test, not(ritsu_model), target_pointer_width = "64"))]
#[test]
fn public_wait_and_shield_fit_the_admission_budget() {
    async fn body() -> u8 {
        let bytes = [0u8; 1024];
        std::future::pending::<()>().await;
        bytes[1]
    }
    let runtime = crate::Runtime::new(1, 1).unwrap();
    let pool = runtime.spawner();
    assert!(std::mem::size_of_val(&pool.spawn_wait(body())) <= 1096);
    assert!(std::mem::size_of_val(&pool.shield(body())) <= 1104);
}
