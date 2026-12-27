use ritsu::{channel::oneshot, LocalExecutor};

fn main() {
    let ex = LocalExecutor::new();
    let (tx, rx) = oneshot::channel();
    let worker = std::thread::spawn(move || tx.send(21).unwrap());
    let task = ex.spawn_local(async move { rx.await.unwrap() * 2 });
    println!("{}", ex.run_until(task).unwrap());
    worker.join().unwrap();
}
