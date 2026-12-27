//! HTTP/2 over TLS with implementations that share no code with hyper, h2 and
//! rustls. curl uses nghttp2, and nginx has its own. Neither needs the
//! internet. A missing one skips its test, except on the Linux runners of CI.
#![cfg(unix)]
mod common;
#[path = "common/tls.rs"]
mod tls;
use bytes::Bytes;
use common::*;
use http_body_util::{BodyExt, Full};
use hyper::{service::service_fn, Request, StatusCode};
use ritsu::{
    io::TcpStream,
    time::{sleep, timeout},
    Runtime,
};
use ritsu_compat::{Compat, HyperExecutor};
use std::{
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use tls::{acceptor, connector, name, Authority};

/// A directory that is removed with everything in it.
struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("ritsu-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Never outlive the test.
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The program, if it works. CI on Linux has to have it.
fn find(program: &str, version: &str, needed: &str) -> Option<PathBuf> {
    let places = ["", "/usr/sbin/"].map(|place| PathBuf::from(format!("{place}{program}")));
    for path in places {
        if let Ok(output) = Command::new(&path).arg(version).output() {
            let text = [output.stdout, output.stderr].concat();
            let text = String::from_utf8_lossy(&text);
            if text.contains(needed) {
                eprintln!("{}", text.lines().next().unwrap_or_default());
                return Some(path);
            }
        }
    }
    let required = cfg!(target_os = "linux") && std::env::var_os("GITHUB_ACTIONS").is_some();
    assert!(!required, "{program} with {needed} is missing");
    eprintln!("skipped, {program} with {needed} is not available");
    None
}

fn pattern(seed: usize, length: usize) -> Bytes {
    (0..length).map(|n| (n / 251 + n + seed) as u8).collect()
}

#[test]
fn curl_talks_to_the_server() {
    const LENGTH: usize = 3 << 20;
    let Some(curl) = find("curl", "--version", "HTTP2") else {
        return;
    };
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    let ca = Authority::new();
    let temp = Temp::new("curl");
    let roots = temp.write("ca.pem", ca.pem());
    within(async {
        let (listener, addr) = bind();
        let acceptor = acceptor(&ca, &["h2"]);
        let connections = executor.clone();
        let server = runtime.spawner().spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let stream = acceptor.accept(stream).await.unwrap();
            assert_eq!(stream.alpn_protocol(), Some(&b"h2"[..]));
            // Three transfers, then curl leaves.
            builder(&connections)
                .serve_connection(Compat::new(stream), service_fn(echo))
                .await
        });
        let mut child = Command::new(curl)
            // Ignore the user's configuration and any proxy.
            .args(["-q", "--noproxy", "*", "-sS", "--http2", "--max-time", "60"])
            .arg("--resolve")
            .arg(format!("localhost:{}:127.0.0.1", addr.port()))
            .args(["-w", "[%{http_version} %{num_connects}]", "--cacert"])
            .arg(&roots)
            .args(["--data-binary", "@-"])
            .args(vec![format!("https://localhost:{}/", addr.port()); 3])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map(Process)
            .unwrap();
        let body = pattern(0, LENGTH);
        // curl reads all of its input before the first transfer. Its output
        // needs a thread, since it does not fit in the pipe.
        child.0.stdin.take().unwrap().write_all(&body).unwrap();
        let mut stdout = child.0.stdout.take().unwrap();
        let output = std::thread::spawn(move || {
            let mut output = Vec::new();
            std::io::Read::read_to_end(&mut stdout, &mut output).unwrap();
            output
        });
        until("curl did not finish", || output.is_finished()).await;
        assert!(child.0.wait().unwrap().success());
        let expected = [&body[..], b"[2 1]", &body, b"[2 0]", &body, b"[2 0]"].concat();
        assert!(output.join().unwrap() == expected);
        server.ok().unwrap().await.unwrap().unwrap();
    });
}

/// Start nginx on a free port, for files in the directory `files`.
async fn nginx(program: &Path, temp: &Temp, ca: &Authority) -> (Process, SocketAddr) {
    let (chain, key) = ca.identity("localhost");
    let encode = |label: &str, der: &[u8]| pem::encode(&pem::Pem::new(label, der));
    temp.write("cert.pem", encode("CERTIFICATE", &chain[0]));
    temp.write("key.pem", encode("PRIVATE KEY", key.secret_der()));
    fs::create_dir_all(temp.0.join("files")).unwrap();
    // Another process may take the port in between, so try again.
    for _ in 0..10 {
        let addr = bind().1;
        let config = format!(
            "daemon off; master_process off; pid nginx.pid; error_log stderr;
            events {{ worker_connections 64; }}
            http {{
                access_log off;
                client_max_body_size 64m;
                client_body_temp_path body; proxy_temp_path proxy; fastcgi_temp_path fastcgi;
                uwsgi_temp_path uwsgi; scgi_temp_path scgi;
                server {{
                    listen {addr} ssl http2;
                    ssl_certificate cert.pem; ssl_certificate_key key.pem;
                    root files;
                    location / {{ dav_methods PUT; }}
                }}
            }}"
        );
        let config = temp.write("nginx.conf", config);
        let child = Command::new(program)
            .arg("-p")
            .arg(&temp.0)
            .arg("-c")
            .arg(config)
            .spawn();
        let mut server = Process(child.unwrap());
        while server.0.try_wait().unwrap().is_none() {
            if TcpStream::connect(addr).await.is_ok() {
                return (server, addr);
            }
            sleep(Duration::from_millis(5)).await;
        }
    }
    panic!("nginx did not start");
}

#[test]
fn nginx_stores_and_returns_files() {
    const FILES: usize = 20;
    let Some(program) = find("nginx", "-V", "http_v2_module") else {
        return;
    };
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    let ca = Authority::new();
    let temp = Temp::new("nginx");
    within(async {
        let (_server, addr) = nginx(&program, &temp, &ca).await;
        let connector = connector(&ca, &["h2", "http/1.1"]);
        let stream = TcpStream::connect(addr).await.unwrap();
        let stream = connector.connect(name("localhost"), stream).await.unwrap();
        assert_eq!(stream.alpn_protocol(), Some(&b"h2"[..]));
        let sender = open(stream, &executor).await;
        let transfers: Vec<_> = (0..FILES)
            .map(|id| {
                let mut sender = sender.clone();
                let work = async move {
                    // The largest one has 4 MiB, the smallest one is empty.
                    let body = pattern(id, id * (4 << 20) / (FILES - 1));
                    let uri = format!("https://localhost/{id}");
                    let put = Request::put(&uri).body(Full::new(body.clone())).unwrap();
                    let response = sender.send_request(put).await.unwrap();
                    assert_eq!(response.status(), StatusCode::CREATED);
                    // A stream that is given up must not disturb the others.
                    let get = || Request::get(&uri).body(Full::default()).unwrap();
                    let _ = timeout(Duration::ZERO, sender.send_request(get())).await;
                    drop(sender.send_request(get()).await.unwrap());
                    let response = sender.send_request(get()).await.unwrap();
                    assert_eq!(response.status(), StatusCode::OK);
                    let received = response.into_body().collect().await.unwrap();
                    assert!(received.to_bytes() == body);
                };
                runtime.spawner().spawn(work).ok().unwrap()
            })
            .collect();
        for transfer in transfers {
            transfer.await.unwrap();
        }
        drop(sender);
        until("the connection stayed", || executor.active() == 0).await;
    });
}
