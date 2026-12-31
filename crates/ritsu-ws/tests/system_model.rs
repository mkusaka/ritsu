//! Generic HTTP switch, not WebSocket handshake validation. One close per side.
mod common;
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_http::{proto::Headers, ClientConnection, ConnectionConfig, Upgrade};
use ritsu_ws::{frame::Role, Config, Error, Message, WebSocket};
use std::{future::pending, io, sync::Arc, time::Duration};

struct Wire {
    early: bool,
    messages: &'static [u8],
    _seat: Arc<()>,
    reply: bool,
    flushed: bool,
    peer: bool,
    output: Vec<u8>,
}

impl AsyncRead for Wire {
    async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let head: Vec<u8>;
        let bytes: &[u8] = if self.reply {
            self.reply = false;
            head = [
                b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
                self.messages,
            ]
            .concat();
            &head
        } else if self.peer {
            self.peer = false;
            b"\x88\x02\x03\xe8"
        } else {
            return pending().await;
        };
        dst[..bytes.len()].copy_from_slice(bytes);
        Ok(bytes.len())
    }
}

impl AsyncWrite for Wire {
    async fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        self.output.extend_from_slice(src);
        Ok(src.len())
    }

    async fn flush(&mut self) -> io::Result<()> {
        if self.early && self.reply {
            pending::<()>().await;
        }
        self.flushed = true;
        Ok(())
    }
}

#[test]
fn system_model_upgrade() {
    for path in include_str!("../../../scripts/models/Upgrade.trace")
        .trim()
        .split("\n\n")
    {
        common::run(async {
            let seat = Arc::new(());
            let wire = Wire {
                early: !path.starts_with("Flush"),
                messages: if path.starts_with("Coalesced") {
                    b"\x81\x011\x81\x012"
                } else {
                    b""
                },
                _seat: seat.clone(),
                reply: true,
                flushed: false,
                peer: false,
                output: vec![],
            };
            let client = ClientConnection::new(wire, ConnectionConfig::default());
            let headers = Headers::from_pairs([("Host", "a"), ("Upgrade", "websocket")]).unwrap();
            let Upgrade::Accepted(_, stream) = client.upgrade("/", &headers).await.unwrap() else {
                panic!("refused")
            };
            let (mut wire, rest) = stream.into_parts();
            assert!(wire.flushed);
            wire.output.clear();
            let mut cfg = Config::default();
            cfg.server_close_timeout = Duration::ZERO;
            if path.contains("Timeout") {
                cfg.close_timeout = Duration::ZERO;
            }
            let mut ws = Some(WebSocket::new(wire, Role::Client, cfg, rest).unwrap());
            for line in path.lines() {
                let fields: Vec<_> = line.split_whitespace().collect();
                let [op, phase, flushed, _, _, frames, _, consumed, connections] = fields[..]
                else {
                    panic!("{line}")
                };
                if op == "Drop" {
                    drop(ws.take());
                    assert_eq!((phase, connections), ("Gone", "0"));
                    assert_eq!(Arc::strong_count(&seat), 1);
                    break;
                }
                let ws = ws.as_mut().unwrap();
                match op {
                    "Reply" | "Coalesced" | "Flush" => (),
                    "ReadEarly" => assert_eq!(
                        ws.recv().await.unwrap(),
                        Some(Message::Text(consumed.into()))
                    ),
                    "Switch" => assert_eq!(ws.get_ref().flushed, flushed == "TRUE"),
                    "Local" => ws.start_close(None),
                    "Peer" => ws.get_mut().peer = true,
                    "Send" if !ws.get_ref().peer => ws.flush().await.unwrap(),
                    "Send" => (), // peer-initiated reply runs inside recv
                    "Complete" => {
                        assert_eq!(ws.recv().await.unwrap(), None);
                        assert_eq!(phase, "Closed");
                        assert!(ws.peer_close().is_some());
                        let frame = &ws.get_ref().output;
                        assert_eq!(frames, "1");
                        assert_eq!(frame[0], 0x88);
                        assert_eq!(frame.len(), 6 + usize::from(frame[1] & 127));
                    }
                    "Timeout" => assert!(matches!(ws.recv().await, Err(Error::CloseTimeout))),
                    _ => panic!("{line}"),
                }
            }
        });
    }
}
