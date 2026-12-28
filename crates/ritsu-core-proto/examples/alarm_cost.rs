//! What a watcher costs that wakes up each millisecond, against others who put its alarm off.
//! CPU time of the threads, as the measurements of the server count it.
//!
//!     cargo run --release -p ritsu-core-proto --example alarm_cost
#[cfg(target_os = "linux")]
fn main() {
    use rustix::{
        io::read,
        time::{
            clock_gettime, timerfd_create, timerfd_settime, ClockId, Itimerspec, TimerfdClockId,
            TimerfdFlags, TimerfdTimerFlags, Timespec,
        },
    };
    use std::{
        sync::{Condvar, Mutex},
        thread,
        time::{Duration, Instant},
    };

    const ROUNDS: u32 = 2_000;
    let cpu = || {
        let time = clock_gettime(ClockId::ThreadCPUTime);
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    };
    let alarm = |nanos| Itimerspec {
        it_interval: Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        },
        it_value: Timespec {
            tv_sec: 0,
            tv_nsec: nanos,
        },
    };
    let show = |what: &str, time: Duration| {
        println!("{what},{:.3}", time.as_secs_f64() * 1e6 / f64::from(ROUNDS));
    };
    println!("what,us of CPU for each");
    for _ in 0..3 {
        // As now: the watcher sleeps with a limit.
        let (lock, bell) = (Mutex::new(()), Condvar::new());
        let before = cpu();
        for _ in 0..ROUNDS {
            let guard = lock.lock().unwrap();
            drop(bell.wait_timeout(guard, Duration::from_millis(1)).unwrap());
        }
        show("a sleep that ends by its limit", cpu() - before);

        let file = timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::empty()).unwrap();
        let set = |nanos| timerfd_settime(&file, TimerfdTimerFlags::empty(), &alarm(nanos));
        let before = cpu();
        for _ in 0..ROUNDS {
            set(1_000_000).unwrap();
            read(&file, &mut [0u8; 8]).unwrap();
        }
        show("setting an alarm and waiting for it", cpu() - before);

        // The watcher waits for the alarm, and this thread puts it off.
        thread::scope(|scope| {
            set(50_000_000).unwrap();
            scope.spawn(|| read(&file, &mut [0u8; 8]).unwrap());
            thread::sleep(Duration::from_millis(5));
            let before = cpu();
            for _ in 0..ROUNDS {
                set(50_000_000).unwrap();
            }
            show(
                "putting off an alarm that somebody waits for",
                cpu() - before,
            );
            // The same with pauses, as between requests, when caches are colder.
            let mut used = Duration::ZERO;
            for _ in 0..ROUNDS {
                thread::sleep(Duration::from_micros(200));
                let before = cpu();
                set(50_000_000).unwrap();
                used += cpu() - before;
            }
            show("the same after a pause of 200 us", used);
            set(1).unwrap();
        });
        let before = cpu();
        for _ in 0..ROUNDS {
            std::hint::black_box(Instant::now());
        }
        show("reading the clock", cpu() - before);
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("Linux only");
}
