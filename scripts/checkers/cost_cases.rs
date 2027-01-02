//! Planted artifact and source cases for scripts/test-costlint.py, not a workspace target.
#![allow(dead_code)]
use std::{
    hint::black_box,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

static WORD: AtomicUsize = AtomicUsize::new(1);
static LOCK: Mutex<usize> = Mutex::new(0);
static OTHER: AtomicUsize = AtomicUsize::new(1);

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_plain(x: usize) -> usize {
    x.wrapping_add(1)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_alloc(x: usize) -> usize {
    *black_box(Box::new(x))
}

#[inline(always)]
fn cost_inline_panic(x: usize) -> usize {
    if x == 0 {
        panic!("planted");
    }
    x
}

#[inline(always)]
fn cost_inline_clean(x: usize) -> usize {
    x.wrapping_mul(3)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_transitive(x: usize) -> usize {
    black_box(cost_inline_clean(x)) + cost_inline_panic(x) + cost_alloc(x)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_lock(x: usize) {
    *LOCK.lock().unwrap() += x;
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_rmw(x: usize) -> usize {
    WORD.fetch_add(x, Ordering::AcqRel)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_indirect(f: fn(usize) -> usize, x: usize) -> usize {
    f(x)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_branch(x: usize) -> usize {
    let result = if x & 1 == 0 {
        WORD.fetch_add(x, Ordering::AcqRel)
    } else {
        OTHER.swap(x, Ordering::AcqRel)
    };
    result ^ WORD.fetch_xor(x, Ordering::AcqRel)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_loop(x: usize) -> usize {
    loop {
        let value = WORD.fetch_add(x, Ordering::AcqRel);
        if black_box(value) & 1 == 0 {
            return value;
        }
    }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_panic_only(x: usize) -> usize {
    if x == 0 {
        black_box(cost_alloc(x));
        panic!("planted panic-only allocation");
    }
    x
}

struct CostOnUnwind(usize);
impl Drop for CostOnUnwind {
    fn drop(&mut self) {
        black_box(cost_alloc(self.0));
    }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_unwind_only(x: usize) -> usize {
    let guard = CostOnUnwind(x);
    let result = cost_panic_only(x);
    std::mem::forget(guard);
    result
}

#[inline(never)]
#[cold]
#[unsafe(export_name = "cost_edge.cold")]
pub fn cost_cold(x: usize) -> usize {
    cost_alloc(x)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn cost_cold_branch(x: usize) -> usize {
    if x == 0 { cost_cold(x) } else { x }
}

#[inline(never)]
fn cost_generic<T>(x: T) -> usize {
    black_box(&x);
    std::mem::size_of::<T>()
}

pub fn cost_never<T>(x: T) -> usize {
    cost_generic(x)
}

fn source_controls() -> usize {
    let small_box = Box::new(3usize); // heap yes
    let small_arc = std::sync::Arc::new(4usize); // heap yes
    let small_vec = vec![1, 2, 3]; // heap yes
    let escapes = Box::new(5usize); // heap no
    let grows = vec![1, 2]; // heap no
    let mut grows = grows;
    grows.push(3);
    black_box(escapes);
    let func: fn(usize) -> usize = cost_plain; // dyn yes
    let ordinary = cost_plain; // dyn no
    let boxed: Box<dyn std::fmt::Display> = Box::new(3); // dyn yes
    let shared: std::sync::Arc<dyn std::fmt::Display> = std::sync::Arc::new(3); // dyn yes
    let borrowed: &dyn std::fmt::Display = &3; // dyn yes
    let mut pinned: std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> = Box::pin(async {}); // dyn yes
    black_box((boxed.to_string(), shared.to_string(), borrowed.to_string()));
    black_box(pinned.as_mut());
    let erased_queue_item: Box<dyn std::fmt::Display> = Box::new(3); // dyn no
    black_box(erased_queue_item);
    let buf = [4];
    let unsafe_lookup = unsafe { *buf.get_unchecked(0) }; // unsafe yes
    let checked_lookup = buf[0]; // unsafe no
    let pin = std::pin::pin!(0);
    *unsafe { pin.get_unchecked_mut() } = 1; // unsafe no: pin projection, not a lookup
    func(*small_box) + *small_arc + small_vec[0] + ordinary(unsafe_lookup + checked_lookup)
}

fn main() {
    let x = black_box(5);
    black_box((
        cost_plain(x),
        cost_transitive(x),
        cost_rmw(x),
        cost_indirect(black_box(cost_plain), x),
        cost_branch(x),
        cost_loop(x),
        cost_unwind_only(x),
        cost_cold_branch(x),
        cost_generic(x),
        cost_generic(x as u16),
    ));
    cost_lock(x);
}
