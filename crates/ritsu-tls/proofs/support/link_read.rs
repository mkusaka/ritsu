//! TLS receive adapter: external observations are supplied by the current call.
use vstd::prelude::*;
#[path = "crates/ritsu-tls/src/stream/session_steps.rs"]
mod session_steps;
fn main() {}

verus! {
mod io {
    use vstd::prelude::*;
    #[derive(PartialEq, Eq)]
    pub enum ErrorKind { WouldBlock, Other }
    pub struct Error { pub kind_value: ErrorKind, pub cause: u64 }
    pub type Result<T> = core::result::Result<T, Error>;
    impl Error {
        pub fn kind(&self) -> (kind: ErrorKind)
            ensures kind == self.kind_value,
        { match self.kind_value { ErrorKind::WouldBlock => ErrorKind::WouldBlock, ErrorKind::Other => ErrorKind::Other } }
    }
}

struct Reader { observation: io::Result<usize> }
impl Reader {
    fn reader(&mut self) -> (out: &mut Self)
        ensures *out == *old(self), *final(out) == *final(self),
    { self }
    fn read(&mut self, _: &mut [u8]) -> (r: io::Result<usize>)
        ensures r == old(self).observation, *final(self) == *old(self),
    {
        match &self.observation {
            Ok(n) => Ok(*n),
            Err(e) => Err(io::Error { kind_value: e.kind(), cause: e.cause }),
        }
    }
}

struct Session<F> { conn: Reader, failure: Option<F> }
impl<F: session_steps::Error<io::Error>> Session<F> {
    fn take(&mut self, dst: &mut [u8]) -> (r: Option<io::Result<usize>>)
        ensures *final(self) == *old(self),
            r == match old(self).conn.observation {
                Err(e) if e.kind_value is WouldBlock => match old(self).failure {
                    Some(f) => Some(Err(session_steps::converted::<F,io::Error>(f))),
                    None => None,
                },
                x => Some(x),
            },
    /* TAKE */
}

struct PacketState(usize);
impl PacketState {
    fn plaintext_bytes_to_read(&self) -> (n: usize) ensures n == self.0 { self.0 }
}
struct Connection { sample: Result<usize,u64> }
impl Connection {
    fn process_new_packets(&mut self) -> (out: Result<PacketState,u64>)
        ensures out == match old(self).sample { Ok(n) => Ok(PacketState(n)), Err(e) => Err(e) },
    {
        match self.sample { Ok(n) => Ok(PacketState(n)), Err(e) => Err(e) }
    }
}

fn packet(conn: &mut Connection, held: &mut usize) -> (out: Option<u64>)
    ensures match old(conn).sample {
        Ok(n) => out.is_none() && *final(held) == n,
        Err(e) => out == Some(e) && *final(held) == *old(held),
    },
/* PACKET */

}
