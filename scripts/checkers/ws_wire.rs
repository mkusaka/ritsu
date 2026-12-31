//! Standalone crate root for the production WebSocket wire modules (without I/O).
#![allow(dead_code)]

#[path = "../../crates/ritsu-ws/src/frame.rs"]
mod frame;
#[path = "../../crates/ritsu-ws/src/message.rs"]
mod message;
#[path = "../../crates/ritsu-ws/src/utf8.rs"]
mod utf8;
use message::{CloseFrame, Message};
