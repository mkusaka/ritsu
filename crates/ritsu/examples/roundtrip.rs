//! A bounded TCP exchange spanning two workers with a local coordinator.
use ritsu::{
    io::{TcpListener, TcpStream},
    time::timeout,
    LocalExecutor, Runtime,
};
use std::{io, time::Duration};

fn main() -> io::Result<()> {
    let rt = Runtime::new(2, 16)?;
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into())?;
    let addr = listener.local_addr()?;
    let mut children = rt.group();
    children
        .spawn(async move {
            let (mut stream, _) = listener.accept().await?;
            let mut byte = [0];
            stream.read_exact(&mut byte).await?;
            stream.write_all(&byte).await
        })
        .unwrap();
    children
        .spawn(async move {
            let mut stream = TcpStream::connect(addr).await?;
            stream.write_all(b"R").await?;
            let mut byte = [0];
            if stream.read(&mut byte).await? != 1 || byte != *b"R" {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(())
        })
        .unwrap();
    let results =
        LocalExecutor::new().run_until(timeout(Duration::from_secs(5), children.join_all()));
    rt.shutdown();
    for result in results.map_err(|_| io::ErrorKind::TimedOut)? {
        result.map_err(|_| io::ErrorKind::Interrupted)??;
    }
    println!("Round trip complete");
    Ok(())
}
