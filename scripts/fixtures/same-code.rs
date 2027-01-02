use ritsu::{channel, LocalExecutor};
fn main() {
    let (tx, rx) = channel::bounded::<u64>(1);
    let (big, mut out) = channel::mpsc::bounded::<String>(8);
    let worker = std::thread::spawn(move || {
        while let Ok(n) = rx.recv_blocking() {
            println!("{n}");
        }
    });
    LocalExecutor::new().run_until(async move {
        for n in 0..9 {
            tx.send(n).await.unwrap();
            let _ = big.try_send(n.to_string());
        }
        drop(big);
        while let Ok(text) = out.recv().await {
            println!("{text}");
        }
    });
    worker.join().unwrap();
    let (send, answer) = ritsu::channel::oneshot::channel();
    send.send(1u8).unwrap();
    let pool = ritsu::sync::Semaphore::new(1);
    let lock = ritsu::sync::Mutex::new(0);
    let table = ritsu::sync::RwLock::new(0);
    let signal = ritsu::sync::Notify::new();
    let (all, mut one) = channel::broadcast::channel(2);
    LocalExecutor::new().run_until(async {
        let _permit = pool.acquire().await;
        *lock.lock().await += answer.await.unwrap();
        *table.write().await += *lock.lock().await;
        signal.notify_one();
        signal.notified().await;
        all.send(*table.read().await).unwrap();
        println!("{}", one.recv().await.unwrap());
        let token = ritsu::sync::CancellationToken::new();
        token.cancel();
        token.cancelled().await;
    });
    let runtime = ritsu::runtime::Runtime::new(2, 8).unwrap();
    let mut set = runtime.join_set();
    for n in 0..4u64 {
        set.spawn(async move { n }).unwrap();
    }
    LocalExecutor::new().run_until(async {
        while let Some((_, n)) = set.join_next().await {
            println!("{}", n.unwrap());
        }
    });
    let (mut read, mut write) = channel::pipe::pipe(4);
    LocalExecutor::new().run_until(async {
        let mut bytes = [0; 3];
        println!("{:?}", write.write_all(b"abc").await);
        println!("{:?} {bytes:?}", read.read_exact(&mut bytes).await);
    });
    LocalExecutor::new().run_until(async {
        let limit = std::num::NonZeroUsize::new(2).unwrap();
        println!(
            "{:?}",
            ritsu::future::buffered((0..5).map(|n| async move { n }), limit).await
        );
        let sum = ritsu::future::shared(async { 6 * 7 });
        println!("{} {}", sum.clone().await, sum.await);
    });
    LocalExecutor::new().run_until(async {
        let file = ritsu::fs::FileSystem::shared()
            .open("Cargo.toml")
            .await
            .unwrap();
        println!("{:?}", file.read_owned(vec![0; 4]).await.unwrap());
        println!(
            "{:?}",
            file.read_vectored_owned(vec![vec![0; 2], vec![0; 3]])
                .await
                .unwrap()
        );
        let mut line = [0; 8];
        println!("{:?}", ritsu::stdio::stdin().read(&mut line).await);
    });
    let driver = ritsu::files::Driver::new(ritsu::files::Policy::Blocking, 2).unwrap();
    let file = std::fs::File::open("Cargo.toml").unwrap();
    let read = driver.read_at(file, vec![0; 4], 0).ok().unwrap();
    println!("{}", LocalExecutor::new().run_until(read).is_ok());
    let local = LocalExecutor::new();
    let task = local.spawn_local(async { 5 });
    println!("{:?}", local.run_until(task).ok());
    let limiter = ritsu::time::RateLimiter::new(
        std::num::NonZeroU32::new(2).unwrap(),
        std::time::Duration::from_millis(1),
    );
    LocalExecutor::new().run_until(async {
        for n in 1..4 {
            println!(
                "{:?} {:?}",
                limiter.try_acquire(n),
                limiter.acquire(n).await
            );
        }
    });
    let (tx, mut rx) = verus_memory::tickets::channel();
    for n in 0..9 {
        println!("{:?}", tx.try_send(n));
    }
    println!("{:?} {} {:?}", rx.try_recv(), tx.close(), rx.try_recv());
}
