use ritsu::io::TcpStream;
use std::io;

// Stage small RESP pieces together without duplicating large bulk payloads.
#[derive(Debug)]
pub(super) struct WriteBuffer {
    pub(super) socket: TcpStream,
    pending: Vec<u8>,
}

impl WriteBuffer {
    const LIMIT: usize = 8 * 1024;

    pub(super) fn new(socket: TcpStream) -> Self {
        Self {
            socket,
            pending: Vec::with_capacity(Self::LIMIT),
        }
    }

    pub(super) async fn write_u8(&mut self, byte: u8) -> io::Result<()> {
        self.write_all(&[byte]).await
    }

    pub(super) async fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > Self::LIMIT - self.pending.len() {
            self.flush().await?;
        }
        if bytes.len() >= Self::LIMIT {
            return self.socket.write_all(bytes).await;
        }
        self.pending.extend_from_slice(bytes);
        Ok(())
    }

    pub(super) async fn flush(&mut self) -> io::Result<()> {
        self.socket.write_all(&self.pending).await?;
        self.pending.clear();
        Ok(())
    }
}
