//! The simulated world, with a small driver as its first user.
use ritsu_check::{
    sim::{now, Event, Faults, Queue, Socket, World},
    simulate, Rng,
};
use shuttle::{sync::Mutex, thread};
use std::{
    io::ErrorKind::WouldBlock,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
    time::Duration,
};

const NOISY: Faults = Faults {
    late: 30,
    repeated: 30,
    lost: 0,
    spurious: 20,
    short: 20,
};

// Two workers share one queue and echo on several sockets. `drain` reads until
// nothing is left, as edges require.
fn echo(world: &World, mut rng: Rng, drain: bool) {
    let queue = Queue::new();
    let mut peers = Vec::new();
    let mut served = Vec::new();
    for key in 0..3 {
        let (server, client) = world.pair(1 + rng.below(3));
        queue.add(&server, key);
        // Bytes that were read and not sent back, and whether the client is done.
        served.push(Mutex::new((Some(server), Vec::new())));
        peers.push(client);
    }
    let served = Arc::new(served);
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let (queue, served) = (queue.clone(), served.clone());
            thread::spawn(move || {
                let mut events = Vec::new();
                while served.iter().any(|entry| entry.lock().unwrap().0.is_some()) {
                    queue.wait(&mut events, None);
                    for Event { key, .. } in &events {
                        let mut entry = served[*key as usize].lock().unwrap();
                        let done = match &*entry {
                            (Some(_), _) => serve(&mut entry, drain),
                            // A repeated event of a socket that is gone.
                            (None, _) => false,
                        };
                        if done {
                            entry.0 = None;
                        }
                    }
                }
                // The other worker may wait for events that nobody sends.
                queue.notify();
            })
        })
        .collect();
    let client_queue = Queue::new();
    for (key, client) in peers.into_iter().enumerate() {
        client_queue.add(&client, key as u64);
        let (mut sent, mut back) = (0, Vec::<u8>::new());
        while back.len() < 5 {
            let mut buffer = [0; 2];
            let wrote = client.try_write(&[1, 2, 3, 4, 5][sent..]);
            sent += wrote.as_ref().map_or(0, |&count| count);
            let read = client.try_read(&mut buffer);
            back.extend(&buffer[..read.as_ref().map_or(0, |&count| count)]);
            if (wrote.is_err() || sent == 5) && read.is_err() {
                client_queue.wait(&mut Vec::new(), None);
            }
        }
        assert_eq!(back, [1, 2, 3, 4, 5]);
    }
    for worker in workers {
        worker.join().unwrap();
    }
}

fn serve((socket, left): &mut (Option<Socket>, Vec<u8>), drain: bool) -> bool {
    let socket = socket.as_ref().expect("checked by the caller");
    loop {
        while !left.is_empty() {
            match socket.try_write(left) {
                Ok(count) => drop(left.drain(..count)),
                Err(error) if error.kind() == WouldBlock => return false,
                Err(_) => return true,
            }
        }
        let mut buffer = [0; 1];
        match socket.try_read(&mut buffer) {
            Ok(0) => return true,
            Ok(count) => left.extend(&buffer[..count]),
            Err(error) => {
                assert_eq!(error.kind(), WouldBlock);
                return false;
            }
        }
        if !drain {
            return false;
        }
    }
}

simulate!(
    echo_survives_late_and_repeated_events,
    (150, 10),
    NOISY,
    |world, rng| {
        echo(&world, rng, true);
    }
);

// The same program with one fault each. The world has to show it.
fn finds(faults: Faults, drain: bool) -> bool {
    (0..20).any(|seed| {
        let run = move || echo(&World::new(seed, faults), Rng::new(seed), drain);
        catch_unwind(AssertUnwindSafe(|| {
            shuttle::check_random_with_seed(run, seed, 20)
        }))
        .is_err()
    })
}

#[test]
#[cfg_attr(miri, ignore = "Shuttle switches stacks")]
fn a_lost_event_or_a_half_read_socket_is_noticed() {
    let lost = Faults {
        lost: 20,
        ..Faults::default()
    };
    assert!(finds(lost, true));
    assert!(finds(Faults::default(), false));
}

simulate!(
    only_the_test_moves_the_clock,
    (50, 10),
    Faults::default(),
    |world, _| {
        let begin = now();
        let queue = Queue::new();
        let sleepers: Vec<_> = [3, 1]
            .map(|seconds| {
                let queue = queue.clone();
                thread::spawn(move || {
                    let due = now() + Duration::from_secs(seconds);
                    queue.wait(&mut Vec::new(), Some(due));
                    assert!(now() >= due);
                })
            })
            .into();
        world.until_waiting(2);
        for seconds in [1, 3] {
            assert!(world.advance_to_next());
            assert_eq!(now() - begin, Duration::from_secs(seconds));
            world.until_expired();
        }
        assert!(!world.advance_to_next());
        for sleeper in sleepers {
            sleeper.join().unwrap();
        }
    }
);

simulate!(removal_and_notification, (50, 10), NOISY, |world, _| {
    let queue = Queue::new();
    let (server, client) = world.pair(1);
    queue.add(&server, 7);
    let mut events = Vec::new();
    while events.is_empty() {
        queue.wait(&mut events, None);
    }
    assert_eq!(events[0].key, 7);
    queue.remove(&server);
    client.try_write(&[1]).unwrap();
    // A late event of the removed socket must not arrive either.
    queue.notify();
    queue.notify();
    queue.wait(&mut events, None);
    assert!(events.is_empty());
    drop(client);
    let mut buffer = [0; 4];
    assert_eq!(server.try_read(&mut buffer).unwrap(), 1);
    assert_eq!(server.try_read(&mut buffer).unwrap(), 0);
    assert!(server.try_write(&[2]).is_err());
});

// Reads until a read is shorter than its buffer, which saves the read that
// returns WouldBlock. Without `closed` the end of the stream can go unnoticed.
fn shortcut(faults: Faults, use_closed: bool) -> bool {
    let run = move |seed| {
        let world = World::new(seed, faults);
        let queue = Queue::new();
        let (server, client) = world.pair(8);
        queue.add(&server, 1);
        let writer = thread::spawn(move || {
            client.try_write(&[1; 6]).unwrap();
        });
        let mut events = Vec::new();
        let (mut total, mut ended) = (0, false);
        while !ended {
            queue.wait(&mut events, None);
            for event in &events {
                let mut buffer = [0; 4];
                while let Ok(count) = server.try_read(&mut buffer) {
                    total += count;
                    ended |= count == 0;
                    if ended || (count < 4 && !(use_closed && event.closed)) {
                        break;
                    }
                }
            }
        }
        assert_eq!(total, 6);
        writer.join().unwrap();
    };
    (0..20).all(|seed| {
        let test = AssertUnwindSafe(|| {
            shuttle::check_random_with_seed(move || run(seed), seed, 50);
        });
        catch_unwind(test).is_ok()
    })
}

#[test]
#[cfg_attr(miri, ignore = "Shuttle switches stacks")]
fn a_short_read_means_drained_only_with_closed_and_without_urgent_data() {
    let calm = Faults::default();
    assert!(shortcut(calm, true));
    assert!(!shortcut(calm, false));
    // The client also stays, so that no end of the stream hides the rest.
    let short = Faults { short: 50, ..calm };
    assert!(!urgent(short));
    assert!(urgent(calm));
}

fn urgent(faults: Faults) -> bool {
    (0..20).all(|seed| {
        let run = move || {
            let world = World::new(seed, faults);
            let queue = Queue::new();
            let (server, client) = world.pair(8);
            queue.add(&server, 1);
            client.try_write(&[1; 3]).unwrap();
            let (mut events, mut total) = (Vec::new(), 0);
            while total < 3 {
                queue.wait(&mut events, None);
                total += server.try_read(&mut [0; 4]).unwrap_or(0);
            }
        };
        let test = AssertUnwindSafe(|| shuttle::check_random_with_seed(run, seed, 20));
        catch_unwind(test).is_ok()
    })
}

simulate!(
    each_event_and_notice_reaches_one_thread,
    (50, 10),
    Faults::default(),
    |world, _| {
        let queue = Queue::new();
        let sockets: Vec<_> = (0..2).map(|_| world.pair(1)).collect();
        let taken = Arc::new(Mutex::new(Vec::new()));
        let threads: Vec<_> = (0..3)
            .map(|_| {
                let (queue, taken) = (queue.clone(), taken.clone());
                thread::spawn(move || {
                    let mut events = Vec::new();
                    queue.wait(&mut events, None);
                    taken.lock().unwrap().push(events.len());
                })
            })
            .collect();
        world.until_waiting(3);
        for (key, (server, _)) in sockets.iter().enumerate() {
            queue.add(server, key as u64);
            // Otherwise one thread can take both events.
            while taken.lock().unwrap().len() <= key {
                thread::yield_now();
            }
        }
        queue.notify();
        for thread in threads {
            thread.join().unwrap();
        }
        let mut taken = taken.lock().unwrap().clone();
        taken.sort_unstable();
        assert_eq!(taken, [0, 1, 1]);
        // Nothing is left for a look.
        queue.wait(&mut Vec::new(), Some(now()));
    }
);
