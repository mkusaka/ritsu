#![cfg(all(target_os = "linux", feature = "uring"))]
use ritsu::{uring::Driver, LocalExecutor};
use std::{
    fs::{File, OpenOptions},
    io,
};

#[test]
fn invalid_capacity_fails_before_setup() {
    for limit in [0, 257] {
        assert_eq!(
            Driver::new(limit).err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

fn temporary_file() -> io::Result<File> {
    let path = std::env::temp_dir().join(format!("ritsu-uring-{}", std::process::id()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}

#[test]
fn native_round_trip() -> io::Result<()> {
    let driver = match Driver::new(8) {
        Ok(driver) => driver,
        Err(err)
            if matches!(err.raw_os_error(), Some(1 | 13 | 38))
                && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
        {
            eprintln!(
                "Skipping native io_uring: {err}. Set RITSU_REQUIRE_URING=1 to require setup."
            );
            return Ok(());
        }
        Err(err) => return Err(err),
    };
    let file = temporary_file()?;
    let ex = LocalExecutor::new();
    let first = driver
        .write_at(file.try_clone()?, b"Rust".to_vec(), 0)
        .unwrap();
    let second = driver
        .write_at(file.try_clone()?, b"IO".to_vec(), 4)
        .unwrap();
    for (op, expected) in [(first, b"Rust".as_slice()), (second, b"IO".as_slice())] {
        let done = ex.run_until(op)?;
        assert_eq!(done.result?, expected.len());
        assert_eq!(done.buffer, expected);
    }
    let mut buffer = Vec::with_capacity(32);
    buffer.resize(3, 0);
    let read = driver.read_at(file.try_clone()?, buffer, 1).unwrap();
    let eof = driver.read_at(file.try_clone()?, vec![0; 8], 6).unwrap();
    let bad = driver
        .write_at(File::open("/dev/null")?, vec![42], 0)
        .unwrap();
    let abandon = driver.read_at(file.try_clone()?, vec![0; 6], 0).unwrap();
    drop(abandon);
    let handle = driver.handle();
    driver.shutdown()?;
    let done = ex.run_until(read)?;
    assert_eq!(done.result?, 3);
    assert_eq!(done.buffer, b"ust");
    assert_eq!(ex.run_until(eof)?.result?, 0);
    let failed = ex.run_until(bad)?;
    assert!(failed.result.is_err());
    assert_eq!(failed.buffer, [42]);
    let rejected = handle.read_at(file, vec![8], 0).err().unwrap();
    assert_eq!(rejected.error.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(rejected.buffer, [8]);
    Ok(())
}
