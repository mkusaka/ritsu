//! Counters of this program and of the runtime, as Prometheus text.
use ritsu_http::Monitor;
use std::{
    fmt::Write,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    time::Instant,
};

/// Adds one to a gauge until dropped.
pub struct Guard(Arc<AtomicUsize>);
impl Guard {
    pub fn new(gauge: &Arc<AtomicUsize>) -> Self {
        gauge.fetch_add(1, Relaxed);
        Self(gauge.clone())
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

#[derive(Default)]
pub struct Counter(AtomicU64);
impl Counter {
    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Relaxed);
    }
    /// Add one and return the new value, which nobody else gets.
    pub fn next(&self) -> u64 {
        self.0.fetch_add(1, Relaxed) + 1
    }
    pub fn get(&self) -> u64 {
        self.0.load(Relaxed)
    }
}

pub struct Metrics {
    pub started: Instant,
    /// Connections and requests of both listeners.
    pub http: Monitor,
    /// Connections that failed before a request, by reason.
    pub handshakes_failed: Counter,
    pub heads_failed: Counter,
    /// Commands running.
    pub hooks: Arc<AtomicUsize>,
    pub requests: Counter,
    /// Responses by first digit of the status. Zero counts failures.
    pub responses: [Counter; 6],
    pub limited: Counter,
    pub bytes_in: Counter,
    pub bytes_out: Counter,
    pub messages: Counter,
    pub lagged: Counter,
    pub evicted: Counter,
    pub hooks_ok: Counter,
    pub hooks_failed: Counter,
    pub hooks_killed: Counter,
    pub compactions: Counter,
    /// Starts of the janitor, one more than its restarts.
    pub janitor_starts: Counter,
    pub abandoned: Counter,
    pub expired: Counter,
}

impl Metrics {
    pub fn new(http: Monitor) -> Self {
        Self {
            started: Instant::now(),
            http,
            handshakes_failed: Counter::default(),
            heads_failed: Counter::default(),
            hooks: Arc::default(),
            requests: Counter::default(),
            responses: Default::default(),
            limited: Counter::default(),
            bytes_in: Counter::default(),
            bytes_out: Counter::default(),
            messages: Counter::default(),
            lagged: Counter::default(),
            evicted: Counter::default(),
            hooks_ok: Counter::default(),
            hooks_failed: Counter::default(),
            hooks_killed: Counter::default(),
            compactions: Counter::default(),
            janitor_starts: Counter::default(),
            abandoned: Counter::default(),
            expired: Counter::default(),
        }
    }

    pub fn render(&self, extra: &[(&str, u64)]) -> String {
        let runtime = ritsu::diagnostics::snapshot();
        let mut text = String::new();
        let mut line = |name: &str, value: u64| {
            let _ = writeln!(text, "{name} {value}");
        };
        line("demo_uptime_seconds", self.started.elapsed().as_secs());
        let http = self.http.stats();
        line("demo_connections", http.connections as u64);
        line("demo_active_requests", http.requests as u64);
        line("demo_connections_total", http.total_connections);
        line("demo_connections_failed_total", http.failed);
        line("demo_handshakes_failed_total", self.handshakes_failed.get());
        line("demo_bad_heads_total", self.heads_failed.get());
        line("demo_connections_aborted_total", http.aborted);
        line("demo_accept_errors_total", http.accept_errors);
        line("demo_hooks_running", self.hooks.load(Relaxed) as u64);
        line("demo_requests_total", self.requests.get());
        for (class, counter) in self.responses.iter().enumerate() {
            let name = format!("demo_responses_total{{class=\"{class}\"}}");
            line(&name, counter.get());
        }
        line("demo_rate_limited_total", self.limited.get());
        line("demo_body_bytes_in_total", self.bytes_in.get());
        line("demo_body_bytes_out_total", self.bytes_out.get());
        line("demo_chat_messages_total", self.messages.get());
        line("demo_chat_lagged_total", self.lagged.get());
        line("demo_chat_evicted_total", self.evicted.get());
        line("demo_hooks_ok_total", self.hooks_ok.get());
        line("demo_hooks_failed_total", self.hooks_failed.get());
        line("demo_hooks_killed_total", self.hooks_killed.get());
        line("demo_compactions_total", self.compactions.get());
        line("demo_janitor_starts_total", self.janitor_starts.get());
        line("demo_abandoned_removed_total", self.abandoned.get());
        line("demo_expired_total", self.expired.get());
        line("demo_log_dropped_total", crate::log::DROPPED.load(Relaxed));
        line("ritsu_polls_total", runtime.polls as u64);
        line("ritsu_budget_yields_total", runtime.budget_yields as u64);
        line("ritsu_ticket_posts_total", runtime.ticket_posts as u64);
        for (name, value) in extra {
            line(name, *value);
        }
        text
    }
}
