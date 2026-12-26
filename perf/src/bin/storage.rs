//! Fixed-depth storage comparisons. A row represents multiple complete batches.
#![forbid(unsafe_code)]
use std::{
    collections::{HashMap, VecDeque},
    hint::black_box,
    sync::{Arc, Mutex},
    time::Instant,
};
use verus_memory::{AdmissionDeque, Arena, ConcurrentSlab, Ring};
const WIDTH: usize = 64;
const LOOPS: usize = 512;
fn measure(mut run: impl FnMut(usize)) {
    for i in 0..LOOPS {
        run(black_box(i));
    }
}
fn compare(name: &str, mut a: impl FnMut(), mut b: impl FnMut()) {
    let sample = |f: &mut dyn FnMut()| {
        let t = Instant::now();
        f();
        t.elapsed().as_nanos()
    };
    for i in 0..12 {
        let (x, y) = if i % 2 == 0 {
            (sample(&mut a), sample(&mut b))
        } else {
            let y = sample(&mut b);
            (sample(&mut a), y)
        };
        println!("{name},{i},{},{x},{y}", WIDTH * LOOPS);
    }
}
fn main() {
    println!("case,sample,items,ritsu_ns,std_ns");
    let mut ring = Ring::with_capacity(WIDTH);
    let mut deque = VecDeque::with_capacity(WIDTH);
    compare(
        "ring",
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    ring.try_push(black_box(seed + n)).unwrap();
                }
                for n in 0..WIDTH {
                    assert_eq!(ring.pop(), Some(seed + n));
                }
            })
        },
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    deque.push_back(black_box(seed + n));
                }
                for n in 0..WIDTH {
                    assert_eq!(deque.pop_front(), Some(seed + n));
                }
            })
        },
    );
    let mut steal = AdmissionDeque::with_capacity(WIDTH);
    compare(
        "steal",
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    let item = black_box(seed + n);
                    steal.push_back(item, item % 4 == 0);
                }
                for _ in 0..WIDTH / 4 {
                    black_box(steal.steal().unwrap());
                }
                for _ in 0..WIDTH * 3 / 4 {
                    black_box(steal.pop_front().unwrap());
                }
            })
        },
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    deque.push_back(black_box(seed + n));
                }
                for _ in 0..WIDTH / 4 {
                    let pos = deque.iter().rposition(|v| v % 4 == 0).unwrap();
                    black_box(deque.remove(pos).unwrap());
                }
                for _ in 0..WIDTH * 3 / 4 {
                    black_box(deque.pop_front().unwrap());
                }
            })
        },
    );
    let mut arena = Arena::new();
    let mut map = HashMap::with_capacity(WIDTH);
    let mut keys = Vec::with_capacity(WIDTH);
    compare(
        "arena",
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    keys.push(arena.insert(black_box(seed + n)));
                }
                for key in keys.drain(..) {
                    black_box(arena.remove(key).unwrap());
                }
            })
        },
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    map.insert(seed + n, black_box(seed + n));
                }
                for n in 0..WIDTH {
                    black_box(map.remove(&(seed + n)).unwrap());
                }
            })
        },
    );
    let slab = ConcurrentSlab::new();
    let table = Mutex::new(HashMap::with_capacity(WIDTH));
    compare(
        "slab",
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    keys.push(slab.insert(black_box(seed + n)));
                }
                for key in keys.drain(..) {
                    let v = slab.acquire(key).unwrap();
                    assert!(slab.retire(key));
                    black_box(*v);
                }
            })
        },
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    table
                        .lock()
                        .unwrap()
                        .insert(seed + n, Arc::new(black_box(seed + n)));
                }
                for n in 0..WIDTH {
                    let v = table.lock().unwrap()[&(seed + n)].clone();
                    assert!(table.lock().unwrap().remove(&(seed + n)).is_some());
                    black_box(*v);
                }
            })
        },
    );
    compare(
        "scoped",
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    keys.push(slab.insert(black_box(seed + n)));
                }
                for key in keys.drain(..) {
                    slab.with(key, |v| {
                        assert!(slab.retire(key));
                        black_box(*v);
                    })
                    .unwrap();
                }
            })
        },
        || {
            measure(|seed| {
                for n in 0..WIDTH {
                    table
                        .lock()
                        .unwrap()
                        .insert(seed + n, Arc::new(black_box(seed + n)));
                }
                for n in 0..WIDTH {
                    let v = table.lock().unwrap()[&(seed + n)].clone();
                    assert!(table.lock().unwrap().remove(&(seed + n)).is_some());
                    black_box(*v);
                }
            })
        },
    );
    let key = slab.insert(5);
    let lease = slab.acquire(key).unwrap();
    let arc = Arc::new(5);
    compare(
        "lease",
        || {
            measure(|_| {
                for _ in 0..WIDTH {
                    black_box(lease.clone());
                }
            })
        },
        || {
            measure(|_| {
                for _ in 0..WIDTH {
                    black_box(arc.clone());
                }
            })
        },
    );
    assert!(slab.retire(key));
}
