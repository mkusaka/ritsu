// Included only in the disposable serve replay. Use the ordinary H1 handler.
use super::*;

pub(super) fn listen(
    cell: Cell,
    listener: std::net::TcpListener,
    workers: usize,
    spawned: bool,
) -> Result<()> {
    assert!(!cell.tls && !cell.ws && !cell.h2);
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let counts = Arc::<Counts>::default();
    let monitor = Monitor::new();
    let stop = ritsu::sync::CancellationToken::new();
    if ARM == "tokio" {
        let rt = tokio_runtime(workers)?;
        let metrics = rt.metrics();
        controls(counts.clone(), monitor, false, move || {
            metrics.num_alive_tasks()
        });
        let accept = async move {
            let listener = tokio::net::TcpListener::from_std(listener)?;
            loop {
                let (s, _) = listener.accept().await?;
                s.set_nodelay(true)?;
                counts.accepted.fetch_add(1, Relaxed);
                let counts = counts.clone();
                tokio::spawn(async move {
                    let result = reference(s, cell, counts.clone()).await;
                    finished(&counts, result);
                });
            }
            #[allow(unreachable_code)]
            Ok::<(), Error>(())
        };
        line(port);
        return if spawned {
            rt.block_on(rt.spawn(accept))?
        } else {
            rt.block_on(accept)
        };
    }
    if ARM == "candidate" {
        use ritsu_core_proto::{net::TcpListener, runtime::Builder};
        use ritsu_http::moving_serve::{serve, ServeConfig};
        let rt = Builder::new(workers)
            .replacement_candidate(false)
            .limit(workers * 16384)
            .build()?;
        let mut config = ServeConfig::default();
        config.max_connections = MAX_CONNECTIONS as usize;
        config.monitor = monitor.clone();
        let meter = rt.spawner();
        controls(counts.clone(), monitor, true, move || {
            meter.inventory().tasks
        });
        let accept = serve(
            TcpListener::from_std(listener)?,
            rt.spawner(),
            config,
            stop,
            move |x| h1_reply(x, cell, counts.clone()),
        );
        line(port);
        if spawned {
            rt.block_on(rt.spawn(accept))
                .map_err(|_| "moving accept task ended")??;
        } else {
            rt.block_on(accept)?;
        }
    } else {
        let rt = ritsu::Runtime::new(workers, 16384)?;
        let mut config = ServeConfig::default();
        config.max_connections = MAX_CONNECTIONS as usize;
        config.monitor = monitor.clone();
        let meter = rt.spawner();
        controls(counts.clone(), monitor, true, move || {
            meter.outstanding_tasks()
        });
        let accept = ritsu_http::serve(
            ritsu::io::TcpListener::from_std(listener)?,
            rt.spawner(),
            config,
            stop,
            move |x| h1_reply(x, cell, counts.clone()),
        );
        line(port);
        if spawned {
            let task = rt.spawn(accept).map_err(|_| "accept task rejected")?;
            rt.block_on(task)
                .map_err(|_| "present accept task ended")??;
        } else {
            rt.block_on(accept)?;
        }
    }
    Err("serve stopped".into())
}
