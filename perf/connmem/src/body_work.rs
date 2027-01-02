//! Checked payload cells for the copy and Arc probes, with a blocking peer.
use super::{
    connect, h2_frame, h2_start, pair, setup, AsyncRead, AsyncWrite, Read, Runtime, Status, Write,
};
use ritsu_http::{
    requests::{serve_requests, Protocol},
    Response, ServerConnection,
};
use ritsu_tls::{rustls, Acceptor, Transport};
use std::{io::BufRead, sync::Arc};
use tokio_tungstenite::tungstenite::{protocol::Role, Message, WebSocket};

const SIZE: usize = 16 * 1024 + 1;

pub(super) async fn http(io: impl AsyncRead + AsyncWrite) {
    ServerConnection::new(io, Default::default())
        .run(&|mut request| async move {
            let body = request.read_to_end(SIZE).await?;
            assert_eq!(body.len(), SIZE);
            assert!(body.iter().all(|&b| b == 42));
            request.respond(Response::new(Status::OK).body(body)).await
        })
        .await
        .unwrap();
}

fn http_echo(rt: &Runtime, op: &'static str, n: usize) {
    let mut request = b"POST / HTTP/1.1\r\nHost: localhost\r\n".to_vec();
    if op == "h1-chunked" {
        request.extend_from_slice(b"Transfer-Encoding: chunked\r\n\r\n");
        for body in vec![42; SIZE].chunks(1024) {
            write!(request, "{:x}\r\n", body.len()).unwrap();
            request.extend_from_slice(body);
            request.extend_from_slice(b"\r\n");
        }
        request.extend_from_slice(b"0\r\n\r\n");
    } else {
        write!(request, "Content-Length: {SIZE}\r\n\r\n").unwrap();
        request.resize(request.len() + SIZE, 42);
    }
    let mut peer = std::io::BufReader::new(setup(rt, op));
    let mut line = String::new();
    let mut reply = vec![0; SIZE];
    for _ in 0..=n {
        peer.get_mut().write_all(&request).unwrap();
        assert_ne!(peer.read_line(&mut line).unwrap(), 0);
        assert!(line.starts_with("HTTP/1.1 200"));
        let mut length = None;
        loop {
            line.clear();
            assert_ne!(peer.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("Content-Length") {
                    assert!(length.replace(value.trim().parse().unwrap()).is_none());
                }
            }
        }
        assert_eq!(length, Some(SIZE));
        peer.read_exact(&mut reply).unwrap();
        assert!(reply.iter().all(|&b| b == 42));
        line.clear();
    }
}

fn h2_echo(rt: &Runtime, n: usize) {
    let Runtime::Ritsu(rt) = rt else {
        panic!("native H2 needs the public runtime spawner")
    };
    let listener = ritsu::io::TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = ritsu::sync::CancellationToken::new();
    let server = rt
        .spawn(serve_requests(
            listener,
            rt.spawner(),
            Default::default(),
            shutdown.clone(),
            |socket| async { Ok((socket, Protocol::H2)) },
            |mut request| async move {
                let body = request.read_to_end(SIZE).await?;
                assert_eq!(body.len(), SIZE);
                assert!(body.iter().all(|&b| b == 42));
                request.respond(Response::new(Status::OK).body(body)).await
            },
        ))
        .unwrap();
    let mut peer = connect(address);
    h2_start(&mut peer);
    let mut payload = [0; 16384];
    let body = [42; 16384];
    let mut request = Vec::new();
    for i in 0..=n {
        let id = u32::try_from(i * 2 + 1).unwrap();
        let mut header = *b"\0\0\x0e\x01\x04\0\0\0\0\x83\x86\x84\x01\x09localhost";
        header[5..9].copy_from_slice(&id.to_be_bytes());
        request.clear();
        request.extend_from_slice(&header);
        for (end, piece) in [(0, body.as_slice()), (1, &[42][..])] {
            request.extend_from_slice(&(piece.len() as u32).to_be_bytes()[1..]);
            request.extend_from_slice(&[0, end]);
            request.extend_from_slice(&id.to_be_bytes());
            request.extend_from_slice(piece);
        }
        peer.write_all(&request).unwrap();
        let mut got_head = false;
        let mut bytes = 0;
        loop {
            let (kind, flags, stream, len) = h2_frame(&mut peer, &mut payload);
            if stream == id {
                got_head |= kind == 1;
                if kind == 0 {
                    assert!(got_head && flags & 8 == 0);
                    assert!(payload[..len].iter().all(|&b| b == 42));
                    bytes += len;
                }
                if matches!(kind, 0 | 1) && flags & 1 != 0 {
                    assert!(got_head);
                    assert_eq!(bytes, SIZE);
                    break;
                }
            }
        }
        let mut update = *b"\0\0\x04\x08\0\0\0\0\0\0\0\0\0";
        update[9..].copy_from_slice(&(SIZE as u32).to_be_bytes());
        peer.write_all(&update).unwrap();
    }
    drop(peer);
    shutdown.cancel();
    rt.block_on(server).unwrap().unwrap();
}

async fn serve_tls(io: impl Transport, acceptor: Acceptor) {
    let mut io = acceptor.accept(io).await.unwrap();
    let mut data = vec![0; SIZE];
    while io.read_exact(&mut data).await.is_ok() {
        io.write_all(&data).await.unwrap();
        io.flush().await.unwrap();
    }
}

fn tls_echo(rt: &Runtime, n: usize) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
    let config = ritsu_tls::server_config(vec![cert.der().clone()], key.into()).unwrap();
    let (peer, socket) = pair();
    let acceptor = Acceptor::new(Arc::new(config));
    let spawn = rt.spawn();
    match rt {
        Runtime::Ritsu(_) => spawn.start(async move {
            serve_tls(ritsu::io::TcpStream::from_std(socket).unwrap(), acceptor).await
        }),
        Runtime::Proto(_) => spawn.start(async move {
            let socket = ritsu_core_proto::net::TcpStream::from_std(socket).unwrap();
            serve_tls(socket.into_split(), acceptor).await
        }),
        Runtime::Tokio(_) => unreachable!(),
    }
    let config = ritsu_tls::client_config(roots).unwrap();
    let session =
        rustls::ClientConnection::new(Arc::new(config), "localhost".try_into().unwrap()).unwrap();
    let mut peer = rustls::StreamOwned::new(session, peer);
    let body = vec![42; SIZE];
    let mut reply = vec![0; SIZE];
    for _ in 0..=n {
        peer.write_all(&body).unwrap();
        peer.flush().unwrap();
        peer.read_exact(&mut reply).unwrap();
        assert_eq!(reply, body);
    }
}

fn ws_echo(rt: &Runtime, n: usize) {
    let mut peer = WebSocket::from_raw_socket(setup(rt, "ws"), Role::Client, None);
    let data = Message::Binary(vec![42; SIZE].into());
    for _ in 0..=n {
        peer.send(data.clone()).unwrap();
        assert_eq!(peer.read().unwrap(), data);
    }
}

pub(super) fn run(rt: &Runtime, op: &str, n: usize) {
    assert!(
        !matches!(rt, Runtime::Tokio(_)),
        "the payload probe compares Ritsu's two cores"
    );
    match op {
        "h1-body" => http_echo(rt, "h1-body", n),
        "h1-chunked" => http_echo(rt, "h1-chunked", n),
        "h2-native" => h2_echo(rt, n),
        "tls" => tls_echo(rt, n),
        "ws-body" => ws_echo(rt, n),
        _ => unreachable!(),
    }
}

#[test]
fn body_probes_check_replies_on_both_cores() {
    for name in ["ritsu", "proto-lazy"] {
        let rt = Runtime::new(name);
        for op in ["h1-body", "h1-chunked", "tls", "ws-body"] {
            run(&rt, op, 2);
        }
        if name == "ritsu" {
            run(&rt, "h2-native", 7);
        }
    }
}
