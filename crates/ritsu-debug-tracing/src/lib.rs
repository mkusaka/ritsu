//! Optional subscriber bridge. Runtime crates do not depend on this crate.
use ritsu_debug::{application, AppPhase, Application, Report};
use std::fmt::{self, Write};
use tracing::{
    field::{Field, Visit},
    span, Event, Metadata, Subscriber,
};
use tracing_subscriber::{layer::Context, registry::LookupSpan, Layer};

/// Records static metadata only unless field names are explicitly allowed.
#[derive(Default)]
pub struct Timeline {
    fields: &'static [&'static str],
}

impl Timeline {
    pub fn with_fields(fields: &'static [&'static str]) -> Self {
        Self { fields }
    }
}

#[derive(Clone, Default)]
struct Fields(Vec<(&'static str, String)>);

struct Select<'a>(&'a [&'static str], &'a mut Fields);
impl Visit for Select<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let name = field.name();
        if !self.0.contains(&name) {
            return;
        }
        let fields = &mut self.1 .0;
        let same = fields.iter().position(|(old, _)| *old == name);
        if same.is_none() && fields.len() == 8 {
            return;
        }
        struct Limited(String);
        impl Write for Limited {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                let left = 128 - self.0.len();
                let end = s.floor_char_boundary(left.min(s.len()));
                self.0.push_str(&s[..end]);
                if end < s.len() {
                    Err(fmt::Error)
                } else {
                    Ok(())
                }
            }
        }
        let mut text = Limited(String::new());
        let _ = write!(&mut text, "{value:?}");
        if let Some(i) = same {
            fields[i].1 = text.0;
        } else {
            fields.push((name, text.0));
        }
    }
}

fn put(phase: AppPhase, id: Option<span::Id>, meta: &'static Metadata<'static>, fields: Fields) {
    // The layer may be used alongside an exporter that accepts these events. Never feed the
    // debugger's own summaries back into its application history.
    if meta.target() == "ritsu::runtime_debug" {
        return;
    }
    application(Application {
        phase,
        span: id.map_or(0, |id| id.into_u64()),
        name: meta.name(),
        target: meta.target(),
        file: meta.file(),
        line: meta.line(),
        level: meta.level().as_str(),
        fields: fields.0,
    });
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Timeline {
    fn on_new_span(&self, attrs: &span::Attributes<'_>, id: &span::Id, cx: Context<'_, S>) {
        if self.fields.is_empty() {
            return;
        }
        let Some(span) = cx.span(id) else {
            return;
        };
        let mut fields = Fields::default();
        attrs.record(&mut Select(self.fields, &mut fields));
        if !fields.0.is_empty() {
            span.extensions_mut().replace(fields);
        }
    }

    fn on_record(&self, id: &span::Id, values: &span::Record<'_>, cx: Context<'_, S>) {
        if self.fields.is_empty() {
            return;
        }
        let Some(span) = cx.span(id) else {
            return;
        };
        let mut extensions = span.extensions_mut();
        let mut fields = extensions.remove::<Fields>().unwrap_or_default();
        values.record(&mut Select(self.fields, &mut fields));
        if !fields.0.is_empty() {
            extensions.insert(fields);
        }
    }

    fn on_enter(&self, id: &span::Id, cx: Context<'_, S>) {
        if ritsu_debug::current_task() == 0 {
            return;
        }
        if let Some(span) = cx.span(id) {
            let fields = if self.fields.is_empty() {
                Fields::default()
            } else {
                span.extensions()
                    .get::<Fields>()
                    .cloned()
                    .unwrap_or_default()
            };
            put(AppPhase::Enter, Some(id.clone()), span.metadata(), fields);
        }
    }

    fn on_exit(&self, id: &span::Id, cx: Context<'_, S>) {
        if ritsu_debug::current_task() == 0 {
            return;
        }
        if let Some(span) = cx.span(id) {
            put(
                AppPhase::Exit,
                Some(id.clone()),
                span.metadata(),
                Fields::default(),
            );
        }
    }

    fn on_event(&self, event: &Event<'_>, cx: Context<'_, S>) {
        if ritsu_debug::current_task() == 0 {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut Select(self.fields, &mut fields));
        put(
            AppPhase::Event,
            cx.event_span(event).map(|span| span.id()),
            event.metadata(),
            fields,
        );
    }
}

/// Send runtime facts to the caller's existing subscriber, off the worker hot path.
/// At most once a second, and at most eight events of each kind per call.
/// Call for successive disjoint captures if repeated observations must not be re-exported.
pub fn emit_runtime(report: &Report<'_>) {
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap();
        let now = Instant::now();
        if last.is_some_and(|at| now.duration_since(at) < Duration::from_secs(1)) {
            return;
        }
        *last = Some(now);
    }
    for row in &report.long_polls {
        tracing::warn!(target: "ritsu::runtime_debug", task = row.task, worker = row.worker,
            ts_us = row.begin_us, duration_us = row.length_us, "long poll");
    }
    for row in &report.scheduling_delays {
        tracing::warn!(target: "ritsu::runtime_debug", task = row.task, worker = row.worker,
            ts_us = row.begin_us, duration_us = row.length_us, "long scheduling delay");
    }
    for &(task, ts_us) in report.ended.iter().rev().take(8) {
        tracing::info!(target: "ritsu::runtime_debug", task, ts_us, "task ended");
    }
}
