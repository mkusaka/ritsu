//! Streams of a caller that report what did not happen, or never finish.
mod common;
use common::run;
use ritsu::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};
use ritsu_ws::{frame::Role, Config, WebSocket};
use std::{future::pending, io, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lie {
    WriteZero,
    WriteTooMuch,
    FlushNever,
}

/// Nothing ever arrives. A second end of a kind would be a loop without a yield.
struct Liar(Lie, usize);

impl AsyncRead for Liar {
    async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
        pending().await
    }
}

impl AsyncWrite for Liar {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.1 += 1;
        assert!(self.1 < 1000, "written again and again");
        Ok(match self.0 {
            Lie::WriteZero => 0,
            Lie::WriteTooMuch => src.len() + 1,
            Lie::FlushNever => src.len(),
        })
    }
    async fn flush(&mut self) -> io::Result<()> {
        if self.0 == Lie::FlushNever {
            return pending().await;
        }
        Ok(())
    }
}

#[test]
fn send_and_close_end_with_an_error() {
    let mut config = Config::default();
    config.send_timeout = Some(Duration::from_millis(50));
    config.close_timeout = Duration::from_millis(50);
    for lie in [Lie::WriteZero, Lie::WriteTooMuch, Lie::FlushNever] {
        for close in [false, true] {
            run(async {
                let mut socket =
                    WebSocket::new(Liar(lie, 0), Role::Server, config.clone(), vec![]).unwrap();
                let end = async {
                    if close {
                        socket.close(None).await
                    } else {
                        socket.send("hello").await
                    }
                };
                let ended = timeout(Duration::from_secs(5), end).await;
                println!("{lie:?} close={close}: {ended:?}");
                assert!(ended.expect("hangs").is_err(), "{lie:?} close={close}");
            });
        }
    }
}
