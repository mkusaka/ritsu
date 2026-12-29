use super::{cx, driver::Driver, mail::*, Socket};
use crate::{Response, ServeConfig};
use ritsu::{sim::Clock, sync::CancellationToken, Runtime};
use ritsu_http_proto::{Headers, Status};
use std::{
    future::{pending, Future},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};

const GET: &[u8] = b"\x82\x86\x84\x01\x01x";
fn setup() -> (Runtime, Driver<Socket>) {
    let rt = Runtime::new(1, 256).unwrap();
    let mut io = Socket::default();
    io.frame(4, 0, 0, &[]);
    let d = Driver::new(io, rt.spawner(), Arc::default(), 1).unwrap();
    (rt, d)
}
async fn hang(_x: Endpoint) -> Result<(), ()> {
    pending().await
}
fn pump<H, F>(d: &mut Driver<Socket>, h: &Arc<H>, done: impl Fn(&Driver<Socket>) -> bool)
where
    H: Fn(Endpoint) -> F + Send + Sync + 'static,
    F: Future<Output = Result<(), ()>> + Send + 'static,
{
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        d.turn(&mut cx(), 0, h).unwrap();
        if done(d) {
            return;
        }
        assert!(Instant::now() < limit, "driver stalled");
        std::thread::yield_now();
    }
}

#[test]
fn d2_reset_in_same_read_even_across_a_turn() {
    let (_rt, mut d) = setup();
    let h = Arc::new(hang);
    for id in [1, 3, 5] {
        d.wire.io.frame(1, 4, id, GET);
    }
    for id in [1, 3] {
        d.wire.io.frame(3, 0, id, &[0; 4]);
    }
    d.wire.io.frame(8, 0, 5, &[0; 4]);
    assert!(d.turn(&mut cx(), 0, &h).unwrap());
    assert!(d.tasks.is_empty());
    d.turn(&mut cx(), 0, &h).unwrap();
    assert!(d.tasks.is_empty());
    assert!(d.wire.io.frames().iter().any(|f| f.0 == 3 && f.2 == 5));
}

#[test]
fn d11_validate_before_commit_and_keep_trailers_separate() {
    let (_rt, mut d) = setup();
    let checked = Arc::new(AtomicUsize::new(0));
    let count = checked.clone();
    let h = Arc::new(move |mut x: Endpoint| {
        let count = count.clone();
        async move {
            let mut b = [0; 4];
            assert_eq!(x.read(&mut b).await?, 4);
            assert_eq!(&b, b"body");
            assert_eq!(x.read(&mut b).await?, 0);
            assert!(!x.request.headers.contains("x"));
            assert_eq!(x.trailers().unwrap().get_str("x"), Some("y"));
            assert!(Response::new(Status::OK).header("x", "a\r\nb").is_err());
            for name in ["connection", "Upgrade", "content-length", "te"] {
                assert!(x
                    .respond(
                        Response::new(Status::OK).header(name, "1").unwrap(),
                        Headers::new()
                    )
                    .await
                    .is_err());
            }
            assert!(x
                .respond(
                    Response::new(Status::OK),
                    Headers::from_pairs([("cookie", "a")]).unwrap()
                )
                .await
                .is_err());
            x.respond(
                Response::new(Status::OK).body(b),
                Headers::from_pairs([("x", "yes")]).unwrap(),
            )
            .await?;
            count.fetch_add(1, Relaxed);
            Ok(())
        }
    });
    d.wire.io.read = 1;
    d.wire.io.write = 1;
    d.wire.io.frame(1, 4, 1, GET);
    d.wire.io.frame(0, 0, 1, b"body");
    d.wire.io.frame(1, 5, 1, b"\x00\x01x\x01y");
    pump(&mut d, &h, |_| checked.load(Relaxed) == 1);
    let frames: Vec<_> = d
        .wire
        .io
        .frames()
        .into_iter()
        .filter(|f| f.2 == 1 && f.0 != 8)
        .collect();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[1], (0, 0, 1, &b"body"[..]));
    assert_eq!(frames[2].1, 5);
}

#[test]
fn shutdown_stops_admission_and_joins() {
    let (rt, d) = setup();
    let stop = CancellationToken::new();
    stop.cancel();
    let server = d.budget.clone();
    let run = d.run(
        Clock::default(),
        stop,
        ServeConfig::default(),
        Arc::new(hang),
    );
    let result = rt
        .block_on(ritsu::time::timeout(Duration::from_secs(5), run))
        .unwrap();
    assert_eq!(result, (Ok(()), 0));
    assert_eq!(server.output.load(Relaxed), 0);
}
