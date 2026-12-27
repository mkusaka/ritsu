//! Interoperability with an independent TLS implementation, if installed.
mod common;
use common::*;
use ritsu::io::TcpListener;
use ritsu_tls::Acceptor;
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

/// Never outlive the test.
struct Client(Child);
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn openssl_client_verifies_and_talks_to_the_server() {
    match Command::new("openssl").arg("version").output() {
        Ok(version) if version.status.success() => {
            eprint!("{}", String::from_utf8_lossy(&version.stdout));
        }
        _ => {
            eprintln!("skipped, openssl is not available");
            return;
        }
    }
    let ca = Authority::new();
    let file = format!("ritsu-tls-{}.pem", std::process::id());
    let roots = Temp(std::env::temp_dir().join(file));
    std::fs::write(&roots.0, ca.pem()).unwrap();
    let mut config = ca.server("localhost");
    config.alpn_protocols = vec![b"ritsu".to_vec()];
    let acceptor = Acceptor::new(Arc::new(config));

    let output = run(async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let child = Command::new("openssl")
            .args(["s_client", "-connect", &address])
            .args(["-servername", "localhost", "-alpn", "ritsu"])
            .args(["-verify_return_error", "-CAfile"])
            .arg(&roots.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut client = Client(child);
        // Keep the pipe open. Its end would close the connection.
        let mut input = client.0.stdin.take().unwrap();
        input.write_all(b"ping\n").unwrap();

        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = acceptor.accept(stream).await.unwrap();
        assert_eq!(stream.server_name(), Some("localhost"));
        assert_eq!(stream.alpn_protocol(), Some(&b"ritsu"[..]));
        let mut line = [0; 5];
        stream.read_exact(&mut line).await.unwrap();
        assert_eq!(&line, b"ping\n");
        stream.write_all(b"pong from ritsu\n").await.unwrap();
        stream.shutdown().await.unwrap();
        // The client exits on close_notify. Versions differ in whether they
        // answer it, so only require the connection to end.
        match stream.read(&mut line).await {
            Ok(0) => (),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => (),
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => (),
            other => panic!("{other:?}"),
        }
        drop(stream);
        let mut output = Vec::new();
        let mut stdout = client.0.stdout.take().unwrap();
        // The connection is over, so the client exits by itself. Its output
        // fits in the pipe.
        drop(input);
        while client.0.try_wait().unwrap().is_none() {
            ritsu::time::sleep(Duration::from_millis(5)).await;
        }
        stdout.read_to_end(&mut output).unwrap();
        output
    });
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("pong from ritsu"), "{output}");
}
