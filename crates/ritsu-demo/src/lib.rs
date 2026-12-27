//! A small paste and chat service built only from the public Ritsu crates.
//! docs/demo.md describes its behavior and what was awkward to write.
#![cfg(all(unix, feature = "service"))]

mod chat;
pub mod config;
mod hook;
mod janitor;
mod limit;
pub mod log;
mod metrics;
mod route;
pub mod server;
mod store;
mod tracked;
