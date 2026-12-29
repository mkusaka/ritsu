//! Starts the binary and talks to it.
#![allow(dead_code)]
use rcgen::{CertificateParams, KeyPair};
use ritsu_http::{Client, ClientConfig, TcpConnector};
use ritsu_tls::{
    http::HttpsConnector,
    rustls::{
        pki_types::{pem::PemObject, CertificateDer},
        ClientConfig as TlsConfig, RootCertStore,
    },
};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::RecvTimeoutError,
    },
    time::Duration,
};

pub type Web = Client<HttpsConnector>;

/// A directory with a certificate, removed at the end of a passing test.
pub struct Site {
    pub root: PathBuf,
}

impl Site {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("ritsu-demo-{}-{n}", std::process::id());
        let root = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let key = KeyPair::generate().unwrap();
        let params = CertificateParams::new(["localhost".to_owned()]).unwrap();
        let cert = params.self_signed(&key).unwrap();
        std::fs::write(root.join("cert.pem"), cert.pem()).unwrap();
        std::fs::write(root.join("key.pem"), key.serialize_pem()).unwrap();
        Self { root }
    }

    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    pub fn tls(&self) -> TlsConfig {
        let mut roots = RootCertStore::empty();
        let cert = CertificateDer::from_pem_file(self.root.join("cert.pem")).unwrap();
        roots.add(cert).unwrap();
        ritsu_tls::client_config(roots).unwrap()
    }

    /// A client with its own connections.
    pub fn web(&self) -> Web {
        let connector = HttpsConnector::new(TcpConnector::new(), self.tls());
        Client::new(connector, ClientConfig::default())
    }

    pub fn start(&self, args: &[&str]) -> Server {
        self.start_with_quota(args, None)
    }

    pub fn start_with_quota(&self, args: &[&str], quota: Option<u16>) -> Server {
        let log = self.root.join("log");
        let stderr = File::options().create(true).append(true).open(&log);
        let mut command = Command::new(env!("CARGO_BIN_EXE_ritsu-demo"));
        command.env_remove("RITSU_DEMO_QUOTA_PORT");
        if let Some(port) = quota {
            command.env("RITSU_DEMO_QUOTA_PORT", port.to_string());
        }
        command
            .args(["--http", "127.0.0.1:0", "--https", "127.0.0.1:0"])
            .arg("--tls-cert")
            .arg(self.root.join("cert.pem"))
            .arg("--tls-key")
            .arg(self.root.join("key.pem"))
            .arg("--data")
            .arg(self.data())
            .args(args)
            .env("RUST_BACKTRACE", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(stderr.unwrap());
        // An option given by the test comes first, so this one wins.
        if let Ok(driver) = std::env::var("RITSU_DEMO_DRIVER") {
            command.args(["--io-driver", &driver]);
        }
        let mut child = command.spawn().unwrap();
        let mut line = String::new();
        let stdout = child.stdout.take().unwrap();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        let address = |scheme: &str| -> SocketAddr {
            let word = line.split_whitespace().find_map(|w| w.strip_prefix(scheme));
            let word = word.unwrap_or_else(|| panic!("{line:?}: {}", read(&log)));
            word.parse().unwrap()
        };
        Server {
            http: address("http="),
            https: address("https="),
            child,
            log,
        }
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept {}", self.root.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

pub fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

pub struct Server {
    pub http: SocketAddr,
    pub https: SocketAddr,
    pub log: PathBuf,
    child: Child,
}

impl Server {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn url(&self, secure: bool, path: &str) -> String {
        if secure {
            format!("https://localhost:{}{path}", self.https.port())
        } else {
            format!("http://{}{path}", self.http)
        }
    }

    pub fn signal(&self, name: &str) {
        let pid = self.pid().to_string();
        let status = Command::new("kill").args([name, &pid]).status();
        assert!(status.unwrap().success());
    }

    /// Wait for the exit, blocking this thread.
    pub fn wait(&mut self, limit: Duration) -> ExitStatus {
        // Do not poll. On macOS a sleep of 5 ms can take 100 and would count
        // as part of the shutdown.
        let (done, late) = std::sync::mpsc::channel::<()>();
        let pid = self.pid().to_string();
        let guard = std::thread::spawn(move || {
            let late = late.recv_timeout(limit) == Err(RecvTimeoutError::Timeout);
            if late {
                let _ = Command::new("kill").args(["-KILL", &pid]).status();
            }
            late
        });
        let status = self.child.wait().unwrap();
        drop(done);
        let late = guard.join().unwrap();
        assert!(!late, "still running: {}", read(&self.log));
        status
    }

    /// Resident memory in KiB, as reported by the system.
    pub fn memory(&self) -> u64 {
        let pid = self.pid().to_string();
        let output = Command::new("ps").args(["-o", "rss=", "-p", &pid]).output();
        let text = String::from_utf8(output.unwrap().stdout).unwrap();
        text.trim().parse().unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One value of the metrics page.
pub fn metric(page: &str, name: &str) -> u64 {
    let line = page.lines().find_map(|line| line.strip_prefix(name));
    let value = line.unwrap_or_else(|| panic!("no {name} in {page}"));
    value.trim().parse().unwrap()
}
