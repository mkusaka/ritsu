use ritsu::{
    io::{AsyncBufRead, AsyncRead, BufReader},
    LocalExecutor,
};
use std::io::{self, ErrorKind, Read};

struct Slice(&'static [u8]);
impl AsyncRead for Slice {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.0.read(dst)
    }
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
    use ritsu::io::{timeout, UnixStream};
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
