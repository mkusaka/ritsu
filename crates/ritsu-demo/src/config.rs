//! Command line options.
use crate::store::MAX_UPLOADS;
use ritsu::{io::IoDriver, runtime::ExperimentalBackend, Runtime};
use std::{net::SocketAddr, num::NonZeroU32, path::PathBuf, str::FromStr, time::Duration};

/// Printed for --help and after a mistake.
pub const USAGE: &str = "\
Usage: ritsu-demo [options]

Listeners
  --http ADDR              Plain HTTP, default 127.0.0.1:8080. 'off' disables it
  --https ADDR             HTTPS, needs --tls-cert and --tls-key
  --tls-cert FILE          PEM certificate chain
  --tls-key FILE           PEM private key
  --allow-host NAME        Accept this Host as well as loopback names. Repeatable.
                           Required to bind to another address
  --max-connections N      Per listener, default 256

Pastes
  --data DIR               Storage, default ./ritsu-demo-data
  --max-paste-bytes N      Default 16777216
  --max-store-bytes N      Default 1073741824
  --max-pastes N           Default 10000
  --ttl-seconds N          Delete older pastes. 0, the default, keeps them
  --compact-ms N           Pause between compactions, default 30000

Command run for each stored paste
  --hook PROGRAM           Absolute path. Runs without a shell
  --hook-arg ARG           Argument before the path of the paste. Repeatable
  --hook-timeout-ms N      Kill it after this time, default 10000
  --hook-jobs N            Run this many at once, default 2

Clients
  --rate N                 Requests per second and client address, default 100.
                           0 disables the limit
  --burst N                Default 200

Runtime
  --workers N              Default: available parallelism
  --capacity N             Tasks per worker, default 1024
  --work-stealing          Let idle workers take tasks that have not started
  --io-driver NAME         worker (default) or reactor
  --backend NAME           mutex (default), ticket, inline, atomic, atomic-slots
                           or embedded
  --drain-ms N             Longest shutdown, default 10000. A request that blocks
                           its thread adds up to 500 ms

Testing
  --chaos-compact N        Panic in every Nth compaction
  --chaos-routes           Serve /chaos/poll, /chaos/pool and /chaos/drop, which
                           block a poll, a pool thread or a destructor forever
";

/// Everything the service can be told.
#[derive(Debug, Clone)]
pub struct Config {
    /// Address for plain HTTP.
    pub http: Option<SocketAddr>,
    /// Address for HTTPS.
    pub https: Option<SocketAddr>,
    /// PEM files with the certificate chain and the private key.
    pub tls: Option<(PathBuf, PathBuf)>,
    /// Names accepted in Host in addition to those of the loopback device.
    pub hosts: Vec<String>,
    /// Limit for each listener.
    pub max_connections: usize,
    /// Root of the paste storage.
    pub data: PathBuf,
    /// Largest paste.
    pub max_paste: u64,
    /// Largest sum of all pastes.
    pub max_store: u64,
    /// Most pastes.
    pub max_pastes: usize,
    /// Age after which a paste is deleted.
    pub ttl: Option<Duration>,
    /// Pause between compactions.
    pub compact_every: Duration,
    /// Program and leading arguments of the command for each paste.
    pub hook: Option<(PathBuf, Vec<String>)>,
    /// Longest run of that command.
    pub hook_timeout: Duration,
    /// Commands running at once.
    pub hook_jobs: usize,
    /// Requests per second for each client address.
    pub rate: Option<NonZeroU32>,
    /// Requests a client can make at once.
    pub burst: NonZeroU32,
    /// Worker threads.
    pub workers: usize,
    /// Tasks per worker.
    pub capacity: usize,
    /// Move tasks that have not started.
    pub stealing: bool,
    /// Which threads wait for sockets.
    pub driver: IoDriver,
    /// Worker implementation.
    pub backend: ExperimentalBackend,
    /// Longest time from a signal to the exit.
    pub drain: Duration,
    /// Panic in every nth compaction.
    pub chaos: Option<NonZeroU32>,
    /// Serve requests that never let go of their thread.
    pub chaos_routes: bool,
}

fn number<T: FromStr>(name: &str, text: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{name}: invalid value {text:?}"))
}

fn positive(name: &str, text: &str) -> Result<usize, String> {
    match number(name, text)? {
        0 => Err(format!("{name} must be positive")),
        n => Ok(n),
    }
}

impl Config {
    /// Parse arguments without the program name. None means --help.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Self>, String> {
        let mut config = Self {
            http: Some(([127, 0, 0, 1], 8080).into()),
            https: None,
            tls: None,
            hosts: Vec::new(),
            max_connections: 256,
            data: "ritsu-demo-data".into(),
            max_paste: 16 << 20,
            max_store: 1 << 30,
            max_pastes: 10_000,
            ttl: None,
            compact_every: Duration::from_secs(30),
            hook: None,
            hook_timeout: Duration::from_secs(10),
            hook_jobs: 2,
            rate: NonZeroU32::new(100),
            burst: NonZeroU32::new(200).unwrap(),
            // RuntimeBuilder has this default but does not reveal it, and the
            // capacity check below needs the number.
            workers: std::thread::available_parallelism().map_or(1, usize::from),
            capacity: 1024,
            stealing: false,
            driver: IoDriver::default(),
            backend: ExperimentalBackend::default(),
            drain: Duration::from_secs(10),
            chaos: None,
            chaos_routes: false,
        };
        let (mut cert, mut key, mut program, mut hook_args) = (None, None, None, Vec::new());
        let mut args = args.into_iter();
        while let Some(name) = args.next() {
            match &*name {
                "--help" => return Ok(None),
                "--work-stealing" => {
                    config.stealing = true;
                    continue;
                }
                "--chaos-routes" => {
                    config.chaos_routes = true;
                    continue;
                }
                _ => {}
            }
            let value = args.next().ok_or(format!("{name} needs a value"))?;
            let millis = || number(&name, &value).map(Duration::from_millis);
            match &*name {
                "--http" if value == "off" => config.http = None,
                "--http" => config.http = Some(number(&name, &value)?),
                "--https" => config.https = Some(number(&name, &value)?),
                "--tls-cert" => cert = Some(value.into()),
                "--tls-key" => key = Some(value.into()),
                "--allow-host" => config.hosts.push(value.to_ascii_lowercase()),
                "--max-connections" => config.max_connections = positive(&name, &value)?,
                "--data" => config.data = value.into(),
                "--max-paste-bytes" => config.max_paste = number(&name, &value)?,
                "--max-store-bytes" => config.max_store = number(&name, &value)?,
                "--max-pastes" => config.max_pastes = number(&name, &value)?,
                "--ttl-seconds" => {
                    let seconds = number(&name, &value)?;
                    config.ttl = (seconds > 0).then(|| Duration::from_secs(seconds));
                }
                "--compact-ms" => config.compact_every = millis()?,
                "--hook" => program = Some(PathBuf::from(value)),
                "--hook-arg" => hook_args.push(value),
                "--hook-timeout-ms" => config.hook_timeout = millis()?,
                "--hook-jobs" => config.hook_jobs = positive(&name, &value)?,
                "--rate" => config.rate = NonZeroU32::new(number(&name, &value)?),
                "--burst" => config.burst = number(&name, &value)?,
                "--workers" => config.workers = positive(&name, &value)?,
                "--capacity" => config.capacity = positive(&name, &value)?,
                "--io-driver" => {
                    config.driver = match &*value {
                        "reactor" => IoDriver::ReactorThread,
                        "worker" => IoDriver::Worker,
                        _ => return Err(format!("unknown I/O driver {value:?}")),
                    }
                }
                "--backend" => {
                    config.backend = match &*value {
                        "mutex" => ExperimentalBackend::Mutex,
                        "ticket" => ExperimentalBackend::Ticket,
                        "inline" => ExperimentalBackend::Inline,
                        "atomic" => ExperimentalBackend::Atomic,
                        "atomic-slots" => ExperimentalBackend::AtomicSlots,
                        "embedded" => ExperimentalBackend::Embedded,
                        _ => return Err(format!("unknown backend {value:?}")),
                    }
                }
                "--drain-ms" => config.drain = millis()?,
                "--chaos-compact" => config.chaos = NonZeroU32::new(number(&name, &value)?),
                _ => return Err(format!("unknown option {name:?}")),
            }
        }
        config.tls = match (cert, key) {
            (Some(cert), Some(key)) => Some((cert, key)),
            (None, None) => None,
            _ => return Err("--tls-cert and --tls-key belong together".into()),
        };
        config.hook = match program {
            // A bare name would be looked up in PATH.
            Some(program) if !program.is_absolute() => {
                return Err("--hook needs an absolute path".into())
            }
            Some(program) => Some((program, hook_args)),
            None if hook_args.is_empty() => None,
            None => return Err("--hook-arg needs --hook".into()),
        };
        config.check()?;
        Ok(Some(config))
    }

    fn check(&self) -> Result<(), String> {
        if self.http.is_none() && self.https.is_none() {
            return Err("no listener is configured".into());
        }
        if self.https.is_some() != self.tls.is_some() {
            return Err("--https, --tls-cert and --tls-key belong together".into());
        }
        let public = |addr: Option<SocketAddr>| addr.is_some_and(|a| !a.ip().is_loopback());
        if self.hosts.is_empty() && (public(self.http) || public(self.https)) {
            return Err("binding to a public address needs --allow-host".into());
        }
        // Each connection is a task, and so is the end of each upload and of
        // each removal. A connection keeps its place while it waits for that
        // one. If the end cannot start, it holds the lock and all others wait
        // for it, so one free place is enough and the rest is reserve.
        // The log and the janitor run all the time.
        let listeners = usize::from(self.http.is_some()) + usize::from(self.https.is_some());
        let tasks = listeners
            .saturating_mul(self.max_connections)
            .saturating_add(self.hook_jobs + 2 + MAX_UPLOADS);
        if self.workers.saturating_mul(self.capacity) < tasks {
            return Err(format!(
                "{} workers with capacity {} cannot hold {tasks} tasks",
                self.workers, self.capacity
            ));
        }
        Ok(())
    }

    /// Start the configured runtime.
    pub fn runtime(&self) -> std::io::Result<Runtime> {
        Runtime::builder()
            .workers(self.workers)
            .capacity(self.capacity)
            .work_stealing(self.stealing)
            .io_driver(self.driver)
            .experimental_backend(self.backend)
            .thread_name("demo")
            .build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Option<Config>, String> {
        Config::parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn defaults_are_loopback_only() {
        let config = parse("").unwrap().unwrap();
        assert!(config.http.unwrap().ip().is_loopback());
        assert!(config.https.is_none() && config.hook.is_none());
    }

    #[test]
    fn mistakes_are_refused() {
        for line in [
            "--http",
            "--http nowhere",
            "--http off",
            "--http 0.0.0.0:80",
            "--https 127.0.0.1:1",
            "--tls-cert a",
            "--hook relative",
            "--hook-arg x",
            "--workers 0",
            "--workers 1 --capacity 300",
            "--backend best",
            "--io-driver epoll",
            "--nonsense 1",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
        assert!(parse("--help").unwrap().is_none());
        assert!(parse("--http 0.0.0.0:80 --allow-host paste.example").is_ok());
    }
}
