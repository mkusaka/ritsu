//! Compose an ordinary fmt layer and an exporter-style layer without a runtime adapter.
use ritsu_core_proto::runtime::Builder;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use tracing::{info, info_span, Instrument, Subscriber};
use tracing_subscriber::{layer::Context, prelude::*, registry::LookupSpan, Layer};

static EXPORTED: AtomicUsize = AtomicUsize::new(0);
struct ExportToMemory;
impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for ExportToMemory {
    fn on_event(&self, event: &tracing::Event<'_>, cx: Context<'_, S>) {
        // Exporter-style correlation uses the subscriber's ordinary span context.
        if cx.event_span(event).is_some_and(|s| s.name() == "request") {
            EXPORTED.fetch_add(1, Relaxed);
        }
    }
}

fn main() {
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_ansi(false))
        .with(ExportToMemory)
        .with(ritsu_debug_tracing::Timeline::default())
        .init();
    let _record = ritsu_debug::session(std::env::args_os().nth(1).expect("existing directory"));
    let runtime = Builder::new(2).build().unwrap();
    let task = runtime.spawn(
        async {
            info!("before query");
            ritsu_core_proto::time::sleep(std::time::Duration::from_millis(25)).await;
            info!("after query");
        }
        .instrument(info_span!("request", request = 17)),
    );
    runtime.block_on(task).unwrap();
    assert_eq!(EXPORTED.load(Relaxed), 2);
    ritsu_debug_tracing::emit_runtime(&ritsu_debug::history(ritsu_debug::Filter::All).report());
}
