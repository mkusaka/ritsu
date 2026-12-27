//! Periodic cleanup.
use crate::{log, server::App};
use ritsu::{
    future::{either, Either},
    sync::CancellationToken,
    time::sleep,
};
use std::{io, sync::Arc};

/// Compact until the token is cancelled.
pub async fn work(app: Arc<App>, stop: CancellationToken) -> io::Result<()> {
    app.metrics.janitor_starts.add(1);
    loop {
        let pause = sleep(app.config.compact_every);
        if let Either::Left(()) = either(stop.cancelled(), pause).await {
            return Ok(());
        }
        compact(&app).await?;
    }
}

async fn compact(app: &App) -> io::Result<()> {
    let abandoned = app.store.remove_abandoned().await?;
    let expired = match app.config.ttl {
        Some(ttl) => app.store.expire(ttl).await?,
        None => 0,
    };
    if let Some(limits) = &app.limits {
        limits.sweep();
    }
    app.room.sweep();
    app.metrics.abandoned.add(abandoned as u64);
    app.metrics.expired.add(expired as u64);
    app.metrics.compactions.add(1);
    if abandoned + expired > 0 {
        let fields: [(&str, &dyn std::fmt::Display); 2] =
            [("abandoned", &abandoned), ("expired", &expired)];
        log::event("info", "compacted", &fields);
    }
    if let Some(n) = app.config.chaos {
        if app.metrics.compactions.get().is_multiple_of(n.get().into()) {
            panic!("requested by --chaos-compact");
        }
    }
    Ok(())
}
