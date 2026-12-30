use ritsu::{
    channel::pipe::pipe,
    io::{AsyncRead, AsyncWrite, BufferPool, Transfer},
    LocalExecutor,
};
use std::{
    future::Future,
    io::ErrorKind,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
};

#[test]
#[should_panic(expected = "pipe capacity must be positive")]
fn a_pipe_cannot_start_without_room_for_a_byte() {
    let _ = pipe(0);
}

#[test]
fn wraparound_partial_prefix_and_drain_after_close() {
    LocalExecutor::new().run_until(async {
        let (mut reader, mut writer) = pipe(5);
        let mut dst = [0; 8];
        assert_eq!(reader.read(&mut []).await.unwrap(), 0);
        assert_eq!(writer.write(b"abcd").await.unwrap(), 4);
        assert_eq!(reader.read(&mut dst[..3]).await.unwrap(), 3);
        assert_eq!(&dst[..3], b"abc");
        assert_eq!(writer.write(b"efgh").await.unwrap(), 1);
        assert_eq!(writer.write(b"fghi").await.unwrap(), 3);
        assert_eq!(writer.write(b"").await.unwrap(), 0);
        drop(writer);
        reader.read_exact(&mut dst[3..]).await.unwrap();
        assert_eq!(&dst, b"abcdefgh");
        assert_eq!(reader.read(&mut dst).await.unwrap(), 0);
        assert_eq!(
            reader.read_exact(&mut dst).await.unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
    });
}

struct Counter(AtomicUsize);
impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn cancelled_wait_deregisters_and_drop_wakes_the_peer() {
    let count = Arc::new(Counter(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let cx = &mut Context::from_waker(&waker);
    let (mut reader, mut writer) = pipe(1);
    let mut dst = [9; 1];
    {
        let mut read = std::pin::pin!(reader.read(&mut dst));
        assert!(read.as_mut().poll(cx).is_pending());
    }
    assert_eq!(dst, [9]);
    let ex = LocalExecutor::new();
    ex.run_until(writer.write_all(&[1])).unwrap();
    assert_eq!(count.0.load(Ordering::Relaxed), 0);
    {
        let mut write = std::pin::pin!(writer.write(&[2]));
        assert!(write.as_mut().poll(cx).is_pending());
    }
    ex.run_until(reader.read_exact(&mut dst)).unwrap();
    assert_eq!(dst, [1]);
    assert_eq!(count.0.load(Ordering::Relaxed), 0);
    ex.run_until(writer.write_all(&[3])).unwrap();
    let mut pending = std::pin::pin!(writer.write(&[4]));
    assert!(pending.as_mut().poll(cx).is_pending());
    drop(reader);
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(
        ex.run_until(pending).unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
}

#[test]
fn transfer_can_resume_and_owned_buffers_return_to_pool() {
    let (mut reader, mut writer) = pipe(2);
    let mut transfer = Transfer::new(&b"abc"[..]);
    {
        let mut op = std::pin::pin!(transfer.write_all(&mut writer));
        assert!(op
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(transfer.position(), 2);
    let pool = BufferPool::new(1, 2).unwrap();
    LocalExecutor::new().run_until(async {
        let (result, buffer) = reader.read_owned(pool.acquire().await).await;
        assert_eq!(result.unwrap(), 2);
        assert_eq!(&*buffer, b"ab");
        transfer.write_all(&mut writer).await.unwrap();
        let (result, buffer) = writer.write_owned(buffer, 1).await;
        assert_eq!(result.unwrap(), 1);
        drop(buffer);
        let mut dst = [0; 2];
        reader.read_exact(&mut dst).await.unwrap();
        assert_eq!(&dst, b"ca");
    });
    assert_eq!(pool.available(), 1);
}

#[test]
fn repeated_backpressure_across_drivers_preserves_byte_order() {
    let data: Vec<_> = (0..if cfg!(miri) { 24 } else { 32768 })
        .map(|i| i as u8)
        .collect();
    let (mut reader, mut writer) = pipe(7);
    std::thread::scope(|scope| {
        let source = &data;
        scope.spawn(move || {
            LocalExecutor::new()
                .run_until(writer.write_all(source))
                .unwrap()
        });
        let mut out = vec![0; data.len()];
        LocalExecutor::new()
            .run_until(reader.read_exact(&mut out))
            .unwrap();
        assert_eq!(out, data);
    });
}
