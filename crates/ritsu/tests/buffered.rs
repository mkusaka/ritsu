use ritsu::{
    io::{AsyncBufRead, AsyncRead, AsyncWrite, BufReader},
    LocalExecutor,
};
use std::io::{self, ErrorKind, IoSlice, Read};

struct Slice<'a>(&'a [u8]);
impl AsyncRead for Slice<'_> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.0.read(dst)
    }
}

/// A duplex stream that takes several buffers at once.
struct Duplex(Vec<usize>);
impl AsyncRead for Duplex {
    async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}
impl AsyncWrite for Duplex {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.0.push(1);
        Ok(src.len())
    }
    async fn write_vectored<'a>(&'a mut self, parts: &'a [IoSlice<'a>]) -> io::Result<usize> {
        self.0.push(parts.len());
        Ok(parts.iter().map(|part| part.len()).sum())
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
}

#[test]
fn vectored_writes_reach_the_source_in_one_call() {
    let mut buffered = BufReader::with_capacity(1, Duplex(Vec::new())).unwrap();
    assert!(buffered.is_write_vectored());
    let parts = [IoSlice::new(b"ab"), IoSlice::new(b"cde")];
    let written = LocalExecutor::new().run_until(buffered.write_vectored(&parts));
    assert_eq!(written.unwrap(), 5);
    assert_eq!(buffered.into_parts().0 .0, [2]);
}

#[test]
fn a_partial_character_survives_an_input_error() {
    struct Parts(u8);
    impl AsyncRead for Parts {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            match self.0 {
                1 => (&b"\xc3"[..]).read(dst),
                2 => Err(ErrorKind::Other.into()),
                3 => (&b"\xa9\n"[..]).read(dst),
                _ => Ok(0),
            }
        }
    }
    LocalExecutor::new().run_until(async {
        let mut reader = BufReader::with_capacity(4, Parts(0)).unwrap();
        let mut bytes = Vec::new();
        let err = reader.read_until(b'\n', &mut bytes, 4).await.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Other);
        assert_eq!(bytes, [0xc3]);
        assert_eq!(reader.read_until(b'\n', &mut bytes, 4).await.unwrap(), 2);
        assert_eq!(bytes, "é\n".as_bytes());
    });
}

#[test]
fn delimiter_and_final_short_record_across_all_splits() {
    LocalExecutor::new().run_until(async {
        for cap in 1..=16 {
            let mut r = BufReader::with_capacity(cap, Slice(b"a|xyz||tail")).unwrap();
            for record in ["a|", "xyz|", "|", "tail", ""] {
                let mut buf = Vec::new();
                assert_eq!(r.read_until(b'|', &mut buf, 5).await.unwrap(), record.len());
                assert_eq!(buf, record.as_bytes());
            }
        }
    })
}

#[test]
fn limit_failure_and_overconsumption_preserve_prefix_and_suffix() {
    LocalExecutor::new().run_until(async {
        assert!(BufReader::with_capacity(0, Slice(b"")).is_err());
        let mut r = BufReader::with_capacity(8, Slice(b"abcdef|xy")).unwrap();
        let mut dst = Vec::new();
        assert_eq!(
            r.read_until(b'|', &mut dst, 3).await.unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(dst, b"abc");
        assert!(r.consume(usize::MAX).is_err());
        assert_eq!(r.buffered(), b"def|x");
        assert_eq!(r.read_until(b'|', &mut dst, 7).await.unwrap(), 4);
        assert_eq!(dst, b"abcdef|");
        let (source, unread) = r.into_parts();
        assert_eq!(unread, b"x");
        assert_eq!(source.0, b"y");
    });
}

#[test]
fn appending_takes_no_memory_for_the_limit() {
    use std::{future::Future, task::Context};
    struct Pending;
    impl AsyncRead for Pending {
        async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
            std::future::pending().await
        }
    }
    let mut out = Vec::new();
    let mut idle = BufReader::with_capacity(4, Pending).unwrap();
    {
        let mut wait = std::pin::pin!(idle.read_append(&mut out, 1 << 20));
        let cx = &mut Context::from_waker(std::task::Waker::noop());
        assert!(wait.as_mut().poll(cx).is_pending());
    }
    assert_eq!(out.capacity(), 0);
    LocalExecutor::new().run_until(async {
        let mut r = BufReader::with_capacity(4, Slice(b"abcdefg")).unwrap();
        assert_eq!(r.read_append(&mut out, 0).await.unwrap(), 0);
        for (limit, all) in [
            (1, &b"a"[..]),
            (usize::MAX, b"abcd"),
            (2, b"abcdef"),
            (usize::MAX, b"abcdefg"),
            (usize::MAX, b"abcdefg"),
        ] {
            let before = out.len();
            let count = r.read_append(&mut out, limit).await.unwrap();
            assert_eq!((count, &out[..]), (all.len() - before, all));
        }
    });
}

#[test]
fn bad_length_report_does_not_publish_bytes() {
    struct Malformed;
    impl AsyncRead for Malformed {
        async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
            Ok(usize::MAX)
        }
    }
    let mut reader = BufReader::with_capacity(8, Malformed).unwrap();
    LocalExecutor::new().run_until(async {
        assert_eq!(reader.read(&mut []).await.unwrap(), 0);
        assert_eq!(
            reader.fill_buf().await.unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert!(reader.buffered().is_empty());
    })
}

#[cfg(unix)]
#[test]
fn cancelled_refill_retains_prefix_and_resumes_without_duplicate_bytes() {
    use ritsu::{io::UnixStream, time::timeout};
    use std::time::Duration;
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(3), async {
            let (mut tx, rx) = UnixStream::pair().unwrap();
            let mut r = BufReader::with_capacity(3, rx).unwrap();
            let mut dst = Vec::new();
            assert_eq!(tx.write(b"abc").await.unwrap(), 3);
            assert_eq!(
                r.read_until(b'|', &mut dst, 3).await.unwrap_err().kind(),
                ErrorKind::InvalidData
            );
            assert_eq!(tx.write(b"d").await.unwrap(), 1);
            assert!(
                timeout(Duration::from_millis(3), r.read_until(b'|', &mut dst, 7))
                    .await
                    .is_err()
            );
            assert_eq!(dst, b"abcd");
            assert_eq!(tx.write(b"e|f").await.unwrap(), 3);
            assert_eq!(r.read_until(b'|', &mut dst, 7).await.unwrap(), 2);
            assert_eq!(dst, b"abcde|");
            let mut byte = [0];
            assert_eq!(r.read(&mut byte).await.unwrap(), 1);
            assert_eq!(byte, [b'f']);
        }))
        .unwrap()
}

#[test]
fn first_match_in_every_lane_with_partial_prefix_and_limits() {
    LocalExecutor::new().run_until(async {
        for cap in [7, 8, 9, 15, 16, 17, 32] {
            for first in 0..32 {
                let mut bytes = [0x80; 33];
                bytes[first] = 0;
                bytes[first + 1] = 0;
                let mut reader = BufReader::with_capacity(cap, Slice(&bytes)).unwrap();
                let mut dst = vec![42];
                let cut = first + 1;
                let err = reader.read_until(0, &mut dst, cut).await.unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidData);
                assert_eq!(&dst[1..], &bytes[..first]);
                assert_eq!(reader.read_until(0, &mut dst, cut + 1).await.unwrap(), 1);
                assert_eq!(dst[0], 42);
                assert_eq!(&dst[1..], &bytes[..=first]);
                dst.clear();
                assert_eq!(reader.read_until(0, &mut dst, 1).await.unwrap(), 1);
                assert_eq!(dst, [0]);
                let (rest, mut suffix) = reader.into_parts();
                suffix.extend_from_slice(rest.0);
                assert_eq!(suffix, &bytes[first + 2..]);
                let mut full = BufReader::with_capacity(cap, Slice(&bytes)).unwrap();
                dst.clear();
                assert_eq!(full.read_until(0, &mut dst, 33).await.unwrap(), first + 1);
                assert_eq!(dst, &bytes[..=first]);
            }
        }
    });
}
