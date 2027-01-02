//! Experimental HTTP/2 protocol components without I/O.

#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
pub mod frame;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
mod frame_bytes;
#[cfg(all(test, feature = "alloc"))]
mod frame_properties;
#[cfg(all(test, feature = "alloc"))]
mod frame_tests;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
pub mod hpack;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
pub mod settings;
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
pub mod streams;
