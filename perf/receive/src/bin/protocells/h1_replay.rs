//! Deterministic source-cost fixture: one ready transport, no socket or OS wake.
use super::*;
use std::sync::Mutex;

struct Wire<'a> {
    input: &'a [u8],
    out: &'a Mutex<Vec<u8>>,
}
impl AsyncRead for Wire<'_> {
    async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let n = self.input.len().min(dst.len());
        dst[..n].copy_from_slice(&self.input[..n]);
        self.input = &self.input[n..];
        Ok(n)
    }
}
impl AsyncWrite for Wire<'_> {
    async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.out.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

pub(super) fn run(kind: &str, count: usize) -> Result<()> {
    let (name, size) = match kind {
        "get" => ("h1", "0"),
        "post" => ("h1", "16384"),
        "post-reader" => ("h1-direct", "16384"),
        "small-chunk" => ("h1-chunk", "4096"),
        _ => return Err("unknown HTTP/1 instruction cell".into()),
    };
    let cell = Cell::parse(name, size, "64")?;
    let mut input = Vec::new();
    let first = if cell.up == 0 { "GET" } else { "POST" };
    for id in 0..count {
        write!(input, "{first} /{id} HTTP/1.1\r\nHost: localhost\r\n")?;
        if id + 1 == count {
            input.extend_from_slice(b"Connection: close\r\n");
        }
        if cell.chunked {
            write!(input, "Transfer-Encoding: chunked\r\n\r\n{:x}\r\n", cell.up)?;
        } else {
            write!(input, "Content-Length: {}\r\n\r\n", cell.up)?;
        }
        input.extend_from_slice(&payload(id as u64, cell.up));
        if cell.chunked {
            input.extend_from_slice(b"\r\n0\r\n\r\n");
        }
    }
    let out = Mutex::new(Vec::new());
    let wire = Wire {
        input: &input,
        out: &out,
    };
    let server = ServerConnection::new(wire, Default::default());
    ritsu::LocalExecutor::new().run_until(
        server.run(&|mut exchange| async move { h1_reply(&mut exchange, cell).await }),
    )?;
    let out = out.into_inner().unwrap();
    let replies = out.windows(15).filter(|w| *w == b"HTTP/1.1 200 OK").count();
    if replies != count {
        return Err("wrong replay reply count".into());
    }
    println!("{replies}");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn instruction_fixtures_complete() {
        for case in ["get", "post", "post-reader", "small-chunk"] {
            super::run(case, 2).unwrap();
        }
    }
}
