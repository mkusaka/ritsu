//! A worker that crashes twice is restarted with backoff, then drains its
//! queue. Cancelling one token stops it and waits for its cleanup.
use ritsu::{
    channel,
    stream::{self, Stream},
    supervisor::{ChildSpec, Reason, Restart, Supervisor},
    sync::CancellationToken,
    time::{timeout, Backoff},
    LocalExecutor, Runtime,
};
use std::{io, pin::pin, time::Duration};

const JOBS: u32 = 100;

fn main() -> io::Result<()> {
    let rt = Runtime::with_work_stealing(2, 16)?;
    let stop = CancellationToken::new();
    let (jobs, queue) = channel::unbounded::<u32>();
    let (done, finished) = channel::unbounded::<u32>();
    let policy = ChildSpec {
        backoff: Backoff::exponential(Duration::from_millis(1), Duration::from_millis(10)),
        ..ChildSpec::new(Restart::OnFailure)
    };
    let group = Supervisor::new(stop.clone()).on_restart(|id, event| {
        println!("{id:?} restarts in {:?}: {:?}", event.delay, event.last);
    });
    let mut run = 0;
    group.add_spawned(policy, &rt.spawner(), move |token| {
        run += 1;
        let (queue, done, crash) = (queue.clone(), done.clone(), run < 3);
        async move {
            if crash {
                return Err(io::Error::other("crashed"));
            }
            let mut jobs = pin!(stream::from_receiver(queue));
            loop {
                ritsu::select! {
                    () = token.cancelled() => return Ok(()),
                    job = jobs.next() => match job {
                        Some(job) => done.try_send(job).map_err(|_| io::ErrorKind::BrokenPipe)?,
                        None => return Ok(()),
                    },
                }
            }
        }
    });
    for job in 0..JOBS {
        jobs.try_send(job).unwrap();
    }
    let work = async {
        let results = async {
            let first = stream::from_receiver(finished).take(JOBS as usize);
            let total: u32 = first.collect().await.into_iter().sum();
            stop.cancel();
            total
        };
        ritsu::join!(results, group.run())
    };
    let (total, reports) = LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(10), work))
        .map_err(|_| io::ErrorKind::TimedOut)?;
    rt.shutdown();
    assert_eq!(total, (0..JOBS).sum());
    let (_, report) = &reports[0];
    assert_eq!((report.reason, report.restarts), (Reason::Shutdown, 2));
    println!("{JOBS} jobs done after {} restarts", report.restarts);
    Ok(())
}
