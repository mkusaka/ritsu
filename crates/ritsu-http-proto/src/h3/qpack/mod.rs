//! RFC 9204 with zero dynamic capacity and zero blocked streams.
mod stream;
#[cfg(test)]
mod tests;
mod types;
pub use stream::Instructions;
pub use types::Error;
