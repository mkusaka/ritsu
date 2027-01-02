// Disposable trial only. The caller owns the idle future and can reclaim it on stop.
async fn drive_pump<F>(
    spawner: &Spawner,
    stop: &Stop,
    stopped: &mut Option<std::time::Instant>,
    admitting: Arc<std::sync::atomic::AtomicBool>,
    future: F,
) -> io::Result<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let slot = Arc::new(std::sync::Mutex::new(Some(Box::pin(future))));
    let lent = Arc::downgrade(&slot);
    let closing = stop.clone();
    let work = std::future::poll_fn(move |cx| {
        let Some(slot) = lent.upgrade() else {
            return Poll::Ready(None);
        };
        let Some(mut task) = slot.lock().unwrap().take() else {
            return Poll::Ready(None);
        };
        if let Poll::Ready(output) = task.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        // Publish before checking stop. A concurrent caller either takes the
        // future or finds this poll in progress and awaits its handback.
        *slot.lock().unwrap() = Some(task);
        if closing.shutdown.is_cancelled()
            || closing.abort.is_cancelled()
            || admitting.load(std::sync::atomic::Ordering::Relaxed)
        {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    });
    let Some(mut worker) = spawn_pump(spawner, work) else {
        let task = slot.lock().unwrap().take().unwrap();
        return Ok(task.await);
    };
    let result = match either(stop.requested(), &mut worker).await {
        Either::Right(done) => done,
        Either::Left(()) => {
            *stopped = Some(ritsu::time::now());
            let idle = slot.lock().unwrap().take();
            if let Some(task) = idle {
                drop(worker);
                return Ok(task.await);
            }
            worker.await
        }
    };
    if let Ok(Some(done)) = result {
        return Ok(done);
    }
    // Refusal or pressure: release the pump's own runtime place before
    // awaiting a connection place, including on a capacity-one runtime.
    let task = slot.lock().unwrap().take();
    match task {
        Some(task) => Ok(task.await),
        None => Err(io::Error::other("accept task ended during its poll")),
    }
}
