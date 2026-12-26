//! Nested futures grow fast. Keep connections cheap to spawn.
mod common;
use common::{pipe, End, WIDE};
use ritsu_ws::{accept, frame::Role, handshake::ServerOptions, Config, WebSocket};
use std::mem::size_of_val;

fn small(size: usize) {
    // The largest is about 1100 bytes with these small streams.
    assert!(size < 2_000, "{size}");
}

#[test]
fn futures_stay_small() {
    let (a, b) = pipe(WIDE);
    let mut socket = WebSocket::new(a, Role::Client, Config::default(), vec![]).unwrap();
    small(size_of_val(&socket.recv()));
    small(size_of_val(&socket.send("x")));
    small(size_of_val(&socket.close(None)));
    let (mut rx, mut tx) = socket.into_split(End::split);
    small(size_of_val(&rx.recv()));
    small(size_of_val(&tx.send("x")));
    small(size_of_val(&tx.close(None)));
    let options = ServerOptions::default();
    small(size_of_val(&accept(b, &options, Config::default())));
}
