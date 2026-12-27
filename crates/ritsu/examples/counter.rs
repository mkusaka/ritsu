//! Loopback counter service. Each client sends one 8-byte increment and
//! receives the committed total. The queue bounds accepted work in transit.
use ritsu::{
    channel::bounded,
    io::{TcpListener, TcpStream},
    sync::CancellationToken,
    time::timeout,
    LocalExecutor, Runtime,
};
use std::{io, time::Duration};

const REQUESTS: u64 = 128;

async fn receive(stream: &mut TcpStream) -> io::Result<u64> {
    let mut bytes = [0; 8];
    let mut offset = 0;
    while offset < bytes.len() {
        let n = stream.read(&mut bytes[offset..]).await?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        offset += n;
    }
    Ok(u64::from_be_bytes(bytes))
}

async fn exercise(rt: &Runtime) -> io::Result<()> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into())?;
    let addr = listener.local_addr()?;
    let (tx, rx) = bounded::<TcpStream>(4);
    let stop = CancellationToken::new();
    let shutdown = stop.clone();
    let server = rt
        .spawn(async move {
            let mut total = 0u64;
            while let Ok(mut socket) = rx.recv().await {
                let increment = receive(&mut socket).await?;
                total = total
                    .checked_add(increment)
                    .ok_or(io::ErrorKind::InvalidData)?;
                socket.write_all(&total.to_be_bytes()).await?;
            }
            shutdown.cancel();
            Ok::<_, io::Error>(total)
        })
        .unwrap();
    let accept = rt
        .spawn(async move {
            for _ in 0..REQUESTS {
                let (socket, _) = listener.accept().await?;
                tx.send(socket)
                    .await
                    .map_err(|_| io::ErrorKind::BrokenPipe)?;
            }
            Ok::<_, io::Error>(())
        })
        .unwrap();
    // Keep a bounded number of TCP connections open even on low-FD runners.
    let mut totals = Vec::new();
    for _ in 0..REQUESTS / 16 {
        let mut clients = rt.group();
        for _ in 0..16 {
            clients
                .spawn(async move {
                    let mut socket = TcpStream::connect(addr).await?;
                    socket.write_all(&1u64.to_be_bytes()).await?;
                    receive(&mut socket).await
                })
                .unwrap();
        }
        for result in clients.join_all().await {
            totals.push(result.map_err(|_| io::ErrorKind::Interrupted)??);
        }
    }
    accept.await.map_err(|_| io::ErrorKind::Interrupted)??;
    let total = server.await.map_err(|_| io::ErrorKind::Interrupted)??;
    stop.cancelled().await;
    totals.sort_unstable();
    assert!(totals.into_iter().eq(1..=REQUESTS));
    assert_eq!(total, REQUESTS);
    Ok(())
}

fn main() -> io::Result<()> {
    let rt = Runtime::with_work_stealing(4, 32)?;
    let result = LocalExecutor::new().run_until(timeout(Duration::from_secs(10), exercise(&rt)));
    rt.shutdown();
    result.map_err(|_| io::ErrorKind::TimedOut)??;
    println!("{REQUESTS} increments acknowledged exactly once");
    Ok(())
}
