//! Reported cursor progression and which session's records are collected.
use vstd::prelude::*;
include!("crates/ritsu/src/io/cursor.rs");
include!("crates/ritsu/src/io/transfer_steps.rs");
fn main() {}

macro_rules! with_cursor {
    (fn advance($b:ident:usize,$e:ident:usize,$n:ident:usize)->Option<usize> $code:block) => {
        verus! {
            fn advance($b:usize,$e:usize,$n:usize)->(out:Option<usize>)
                ensures out == if $b <= $e && $n <= $e-$b {Some(($b+$n) as usize)} else {None},
            $code
        }
    };
}
macro_rules! with_count {
    (fn commit_count($p:ident:&mut usize,$l:ident:usize,$n:ident:usize)->bool $code:block) => {
        verus! {
            fn commit_count($p:&mut usize,$l:usize,$n:usize)->(out:bool)
                ensures out == (0 < $n && *old($p) <= $l && $n <= $l-*old($p)),
                    *final($p) == if out {(*old($p) + $n) as usize} else {*old($p)},
            $code
        }
    };
}

cursor_steps!(with_cursor);
transfer_steps!(with_count);

verus! {
mod io {
    pub type Result<T> = core::result::Result<T, ErrorKind>;
    #[derive(Copy, Clone)]
    pub enum ErrorKind { InvalidData, WriteZero }
}
struct Transfer<'a> { bytes: &'a [u8], position: usize }
impl<'a> Transfer<'a> {
    fn suffix(&self) -> (out: &[u8])
        requires self.position <= self.bytes.len(),
        ensures out@ == self.bytes@.skip(self.position as int),
    { /* SUFFIX */ }

    fn record(&mut self, len: usize, count: usize, zero: io::ErrorKind) -> (out: io::Result<()>)
        ensures final(self).bytes == old(self).bytes,
            out == if count == 0 { Err(zero) } else if old(self).position <= len && count <= len - old(self).position {
                Ok(())
            } else { Err(io::ErrorKind::InvalidData) },
            final(self).position == if out.is_ok() { (old(self).position + count) as usize } else { old(self).position },
    /* COMMIT */

    fn progress(&mut self, count: usize) -> (out: io::Result<()>)
        requires old(self).position <= old(self).bytes.len(),
        ensures final(self).bytes == old(self).bytes, final(self).position <= final(self).bytes.len(),
            out.is_err() ==> final(self).position == old(self).position,
            out.is_ok() ==> final(self).position == old(self).position + count,
            final(self).bytes@.take(final(self).position as int) == old(self).bytes@.take(old(self).position as int)
                + old(self).bytes@.subrange(old(self).position as int, final(self).position as int),
    {
        let len = self.bytes.len();
        let out = self.record(len, count, io::ErrorKind::WriteZero);
        proof {
            assert(self.bytes@.take(self.position as int) =~= old(self).bytes@.take(old(self).position as int)
                + old(self).bytes@.subrange(old(self).position as int, self.position as int));
        }
        out
    }
}

// Native locks and rustls queue mutation are boundary effects. This model
// tracks which guarded queue is used, not the cryptographic transformation.
#[derive(Copy, Clone)]
struct Guard { owner: usize, pending: usize }
fn collect_guard(fallback: Guard, admission: Option<Guard>) -> (used: Guard)
    ensures used == if admission is Some { admission.unwrap() } else { fallback },
{ /* GUARD */ }
}
