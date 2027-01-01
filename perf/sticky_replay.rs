//! Linux attribution control, not a runtime. The driver sends five complete frames,
//! then one start byte per worker. Every frame must take exactly one read and write.
use std::future::{Future, poll_fn};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

fn owner(request: usize, alternate: bool) -> usize {
    (request ^ (request / 64 * usize::from(alternate))) & 1
}

async fn echo(mut socket: TcpStream) {
    let mut frame = [0; 64];
    poll_fn(|_| {
        assert_eq!(socket.read(&mut frame).unwrap(), frame.len());
        frame[0] = 0;
        assert_eq!(socket.write(&frame).unwrap(), frame.len());
        assert_eq!(
            socket.read(&mut frame).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        Poll::<()>::Pending
    })
    .await;
}

fn main() {
    let mut args = std::env::args().skip(1);
    let alternate = match args.next().unwrap().as_str() {
        "alternate" => true,
        "fixed" => false,
        _ => panic!("unknown placement"),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    println!("listening {}", listener.local_addr().unwrap());
    let accept = || listener.accept().unwrap().0;
    let tasks: Vec<_> = (0..64)
        .map(|_| {
            let socket = accept();
            socket.set_nonblocking(true).unwrap();
            socket.set_nodelay(true).unwrap();
            Mutex::new((Box::pin(echo(socket)), None))
        })
        .collect();
    std::thread::scope(|scope| {
        let tasks = &tasks;
        for worker in 0..2 {
            let mut start = accept();
            let cpu = args.next().unwrap();
            scope.spawn(move || {
                let tid = std::fs::read_link("/proc/thread-self").unwrap();
                assert!(
                    std::process::Command::new("taskset")
                        .args(["-pc", &cpu])
                        .arg(tid.file_name().unwrap())
                        .output()
                        .unwrap()
                        .status
                        .success()
                );
                let mut cx = Context::from_waker(Waker::noop());
                let (mut polls, mut changes) = (0, 0);
                println!("ready {worker}");
                for batch in 0..10_000 {
                    start.read_exact(&mut [0]).unwrap();
                    for request in batch * 5..batch * 5 + 5 {
                        if owner(request, alternate) == worker {
                            let mut task = tasks[request % 64].try_lock().unwrap();
                            if let Some(last) = task.1.replace(worker) {
                                assert_eq!(last != worker, alternate);
                                changes += usize::from(last != worker);
                            }
                            assert!(task.0.as_mut().poll(&mut cx).is_pending());
                            polls += 1;
                        }
                    }
                }
                println!("done {polls} {changes}");
            });
        }
    });
}

#[test]
fn each_connection_stays_or_switches_after_every_poll() {
    for alternate in [false, true] {
        let mut per_worker = [0; 2];
        for request in 0..50_000 {
            let worker = owner(request, alternate);
            assert_eq!(worker != owner(request + 64, alternate), alternate);
            per_worker[worker] += 1;
        }
        assert_eq!(per_worker, [25_000; 2]);
    }
}
