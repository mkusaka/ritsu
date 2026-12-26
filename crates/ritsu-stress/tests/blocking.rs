//! Blocking pools, cursor files and positional file drivers with dropped
//! operations.

use ritsu::{
    blocking::Pool,
    files::{Backend, Driver, Policy},
    fs::{AsyncSeek, FileSystem},
    io::AsyncRead,
};
use ritsu_stress::adapter::{submit, submit_wait, Refused};
use ritsu_stress::chaos::{block_on, cut, maybe, until};
use ritsu_stress::harness::{inject, lock, Tracer};
use ritsu_stress::{note, stress, Ledger};
use std::{
    fs::File,
    future::Future,
    io::{ErrorKind, SeekFrom},
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("ritsu-stress-{}-{id}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Accepted jobs run exactly once and refused ones never.
#[test]
fn pool_storm() {
    stress("pool_storm", |rng| {
        let pool = Arc::new(Pool::new(rng.range(1, 3), rng.range(1, 5)).unwrap());
        let ledger = Ledger::new();
        let ran = Arc::new(Mutex::new(Vec::new()));
        let close = rng.chance(30);
        let callers: Vec<_> = (0..rng.range(1, 3))
            .map(|_| {
                let (pool, ledger, ran) = (pool.clone(), ledger.clone(), ran.clone());
                let (mut rng, tracer) = (rng.fork(), Tracer::current());
                std::thread::spawn(move || {
                    tracer.enter();
                    // Accepted, refused, and unknown because of a drop.
                    let mut fates = [Vec::new(), Vec::new(), Vec::new()];
                    for _ in 0..rng.range(1, 40) {
                        let input = ledger.token();
                        let id = input.id;
                        let output = ledger.token();
                        let answer = output.id;
                        let panics = rng.chance(15);
                        let ran = ran.clone();
                        let job = move || {
                            // Capture the token and not only its number.
                            let input = input;
                            lock(&ran).push(input.id);
                            if panics {
                                inject();
                            }
                            output
                        };
                        let result = if rng.chance(50) {
                            Some(submit(&pool, job))
                        } else {
                            block_on(maybe(&mut rng, submit_wait(&pool, job)))
                        };
                        note(|| format!("job {id}: {:?}", result.as_ref().map(|r| r.is_ok())));
                        match result {
                            None => fates[2].push(id),
                            Some(Err(refused)) => {
                                assert!(refused == Refused::Full || close);
                                assert!(ledger.dropped(id) && ledger.dropped(answer));
                                fates[1].push(id);
                            }
                            Some(Ok(reply)) => {
                                fates[0].push(id);
                                let polls = if rng.chance(30) {
                                    rng.below(3)
                                } else {
                                    usize::MAX
                                };
                                match block_on(cut(reply, polls)) {
                                    Some(Ok(output)) => assert!(!panics && output.id == answer),
                                    Some(Err(_)) => assert!(panics, "a result was lost"),
                                    None => {}
                                }
                            }
                        }
                    }
                    fates
                })
            })
            .collect();
        if close {
            // A dropped drain leaves the pool closed.
            block_on(cut(pool.drain(), rng.below(3)));
        }
        let fates: Vec<_> = callers.into_iter().map(|t| t.join().unwrap()).collect();
        block_on(pool.drain()).unwrap();
        assert_eq!(submit(&pool, || ()).err(), Some(Refused::Closed));
        let mut ran = std::mem::take(&mut *lock(&ran));
        ran.sort_unstable();
        let count = ran.len();
        ran.dedup();
        assert_eq!(count, ran.len(), "a job ran twice");
        for [accepted, refused, _] in &fates {
            let has = |id: &usize| ran.binary_search(id).is_ok();
            assert!(accepted.iter().all(has), "an accepted job did not run");
            assert!(!refused.iter().any(has), "a refused job ran");
        }
        Arc::into_inner(pool).unwrap().shutdown();
        ledger.verify();
    });
}

/// Cursor writes stay in order. A dropped one is applied completely or not at
/// all, and an acknowledged one is in the file.
#[test]
fn cursor_writes_keep_their_order() {
    stress("cursor_writes_keep_their_order", |rng| {
        let temp = Temp::new();
        let fs = FileSystem::new(rng.range(1, 3), rng.range(1, 4)).unwrap();
        let path = temp.0.join("log");
        let mut acknowledged = Vec::new();
        let count = rng.range(1, 40) as u64;
        block_on(async {
            let mut file = fs.create(&path).await.unwrap();
            for id in 0..count {
                let write = file.write_owned(id.to_le_bytes().to_vec());
                if let Some(result) = maybe(rng, write).await {
                    let (buffer, written) = result.unwrap();
                    assert_eq!((buffer, written.unwrap()), (id.to_le_bytes().to_vec(), 8));
                    acknowledged.push(id);
                }
            }
            // The cursor operations before this one are finished afterwards.
            let end = file.seek(SeekFrom::Current(0)).await.unwrap();
            assert_eq!(end, file.metadata().await.unwrap().len());
            assert_eq!(file.seek(SeekFrom::Start(0)).await.unwrap(), 0);
            let mut records = Vec::new();
            loop {
                let (buffer, read) = file.read_owned(vec![0; 8]).await.unwrap();
                match read.unwrap() {
                    0 => break,
                    8 => records.push(u64::from_le_bytes(buffer.try_into().unwrap())),
                    n => panic!("a record of {n} bytes"),
                }
            }
            assert!(records.is_sorted_by(|a, b| a < b), "order {records:?}");
            for id in &acknowledged {
                assert!(records.binary_search(id).is_ok(), "record {id} is missing");
            }
            file.close().await.unwrap();
            assert_eq!(fs.read(&path).await.unwrap().len(), records.len() * 8);
            fs.remove_file(&path).await.unwrap();
        });
        fs.shutdown();
    });
}

/// A dropped read gives its bytes to the next one, whether it waited for its
/// turn, for room in the queue, for a worker or for its result. Positional
/// reads of the same file do not move the cursor.
#[test]
fn dropped_reads_keep_the_cursor() {
    stress("dropped_reads_keep_the_cursor", |rng| {
        let temp = Temp::new();
        let fs = FileSystem::new(rng.range(1, 3), rng.range(1, 3)).unwrap();
        let driver = Driver::new(Policy::Blocking, 4).unwrap();
        let path = temp.0.join("data");
        let expected: Vec<u8> = (0..rng.range(1, 2000)).map(|n| (n % 251) as u8).collect();
        std::fs::write(&path, &expected).unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            // Keep the queue full from time to time.
            let (fs, path, done) = (&fs, &path, &done);
            for _ in 0..rng.below(4) {
                scope.spawn(move || {
                    while !done.load(Ordering::Relaxed) {
                        block_on(fs.metadata(path)).unwrap();
                    }
                });
            }
            let seen = std::panic::catch_unwind(AssertUnwindSafe(|| {
                block_on(async {
                    let mut file = fs.open(path).await.unwrap();
                    let mut seen = Vec::new();
                    loop {
                        let mut buffer = [0; 40];
                        let size = rng.range(1, 40);
                        let other = rng
                            .chance(30)
                            .then(|| file.read_at(&driver, vec![0; 8], 0).ok())
                            .flatten();
                        let read = AsyncRead::read(&mut file, &mut buffer[..size]);
                        let count = maybe(rng, read).await.map(|count| count.unwrap());
                        if let Some(other) = other.filter(|_| rng.chance(50)) {
                            other.await.unwrap().result.unwrap();
                        }
                        match count {
                            None => {
                                let position = file.seek(SeekFrom::Current(0));
                                if let Some(position) = maybe(rng, position).await {
                                    assert_eq!(position.unwrap(), seen.len() as u64);
                                }
                            }
                            Some(0) => break,
                            Some(count) => seen.extend_from_slice(&buffer[..count]),
                        }
                    }
                    file.close().await.unwrap();
                    seen
                })
            }));
            done.store(true, Ordering::Relaxed);
            match seen {
                Ok(seen) => assert_eq!(seen, expected),
                Err(payload) => std::panic::resume_unwind(payload),
            }
        });
        driver.shutdown().unwrap();
        fs.shutdown();
    });
}

const BLOCK: usize = 64;

/// Poll with a manual driver, which only works when it is stepped.
fn wait<F: Future>(driver: &mut Driver, future: F) -> F::Output {
    if driver.backend() == Backend::Manual {
        while driver.step().unwrap() {}
    }
    block_on(future)
}

/// Every block of the file has one writer at a time. The model holds the
/// values that the block may have.
#[test]
fn positional_driver_storm() {
    stress("positional_driver_storm", |rng| {
        let temp = Temp::new();
        let path = temp.0.join("blocks");
        let options = || File::options().read(true).write(true).open(&path).unwrap();
        let blocks = rng.range(1, 6);
        std::fs::write(&path, vec![0; blocks * BLOCK]).unwrap();
        let file = options();
        let capacity = rng.range(1, 6);
        let policy = [Policy::Auto, Policy::Blocking, Policy::Manual][rng.below(3)];
        let mut driver = Driver::new(policy, capacity).unwrap();
        note(|| format!("{policy:?}, capacity {capacity}"));
        let mut contents: Vec<u8> = vec![0; blocks];
        let mut pending: Vec<Option<(ritsu::files::Operation, u8, bool)>> =
            (0..blocks).map(|_| None).collect();
        let mut value = 0u8;
        for _ in 0..rng.range(5, 80) {
            let block = rng.below(blocks);
            let offset = (block * BLOCK) as u64;
            if let Some((operation, new, write)) = pending[block].take() {
                let cancelled = rng.chance(30) && operation.cancel();
                note(|| format!("finish block {block}, cancelled {cancelled}"));
                let done = wait(&mut driver, operation).unwrap();
                assert_eq!(done.buffer.len(), BLOCK, "another buffer");
                match done.result {
                    Ok(count) => {
                        assert!(!cancelled && count == BLOCK);
                        if write {
                            contents[block] = new;
                        }
                        assert_eq!(done.buffer, [contents[block]; BLOCK]);
                    }
                    Err(error) => {
                        assert!(cancelled, "{error}");
                        assert_eq!(error.kind(), ErrorKind::Interrupted);
                    }
                }
                continue;
            }
            value = value.wrapping_add(1);
            let write = rng.chance(60);
            let result = if write {
                driver.write_at(file.try_clone().unwrap(), vec![value; BLOCK], offset)
            } else {
                driver.read_at(file.try_clone().unwrap(), vec![value; BLOCK], offset)
            };
            note(|| format!("start block {block}, write {write}, {}", result.is_ok()));
            match result {
                Ok(operation) => pending[block] = Some((operation, value, write)),
                Err(rejected) => {
                    assert_eq!(rejected.error.kind(), ErrorKind::WouldBlock);
                    assert_eq!(rejected.buffer, [value; BLOCK]);
                    let active = pending.iter().flatten().count();
                    // Finished and cancelled entries can still hold capacity.
                    assert!(active > 0 || driver.backend() != Backend::Manual);
                    if driver.backend() == Backend::Manual {
                        while driver.step().unwrap() {}
                    }
                }
            }
        }
        // Dropping an operation may stop it or not.
        let mut unsure = vec![None; blocks];
        for (block, operation) in pending.into_iter().enumerate() {
            if let Some((operation, new, true)) = operation {
                drop(operation);
                unsure[block] = Some(new);
            }
        }
        // All capacity returns once the driver is quiet.
        let mut held = Vec::new();
        until(|| {
            if driver.backend() == Backend::Manual && held.is_empty() {
                while driver.step().unwrap() {}
            }
            match driver.read_at(file.try_clone().unwrap(), vec![0; 1], 0) {
                Ok(operation) => held.push(operation),
                Err(error) => assert_eq!(error.error.kind(), ErrorKind::WouldBlock),
            }
            held.len() == capacity
        });
        for operation in held {
            assert_eq!(wait(&mut driver, operation).unwrap().result.unwrap(), 1);
        }
        driver.shutdown().unwrap();
        let data = std::fs::read(&path).unwrap();
        for (block, chunk) in data.chunks(BLOCK).enumerate() {
            assert!(chunk.iter().all(|&byte| byte == chunk[0]), "a torn block");
            let expected = chunk[0] == contents[block] || Some(chunk[0]) == unsure[block];
            assert!(expected, "block {block} has {}", chunk[0]);
        }
    });
}

/// A busy pool makes operations wait.
#[test]
fn file_operations_wait_for_the_pool() {
    let temp = Temp::new();
    let path = temp.0.join("file");
    std::fs::write(&path, "data").unwrap();
    let fs = Arc::new(FileSystem::new(1, 1).unwrap());
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (fs, path) = (fs.clone(), path.clone());
            std::thread::spawn(move || {
                for _ in 0..50 {
                    assert_eq!(block_on(fs.read(&path)).unwrap(), b"data");
                }
            })
        })
        .collect();
    let failed = threads.into_iter().filter_map(|t| t.join().err()).count();
    assert_eq!(failed, 0, "threads saw a busy pool");
}
