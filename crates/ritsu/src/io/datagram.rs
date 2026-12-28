//! Receiving a datagram into an empty buffer.
use std::io;

/// Take a datagram also with an empty buffer, and lose its bytes as with any buffer that is too
/// small. macOS returns zero from such a call at once and takes nothing, even if nothing has
/// arrived. `size` names the number of bytes in the result.
pub(crate) fn receive<R>(
    buffer: &mut [u8],
    receive: impl FnOnce(&mut [u8]) -> io::Result<R>,
    size: impl FnOnce(&mut R) -> &mut usize,
) -> io::Result<R> {
    if !cfg!(target_os = "macos") || !buffer.is_empty() {
        return receive(buffer);
    }
    let mut result = receive(&mut [0])?;
    *size(&mut result) = 0;
    Ok(result)
}
