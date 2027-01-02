//! Painted high-water mark of one synchronous call (or one poll) on its pthread stack.
use super::memory::{compare, enforce, Level, Metric, Verdict};
use std::{
    future::{poll_fn, Future},
    pin::pin,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};

#[derive(Default)]
pub struct Polls {
    maximum: AtomicUsize,
    thread_maximum: AtomicUsize,
    samples: AtomicUsize,
    incomplete: AtomicBool,
}

impl Polls {
    pub async fn measure<F: Future>(&self, future: F) -> F::Output {
        let mut future = pin!(future);
        poll_fn(|cx| self.turn(|| future.as_mut().poll(cx))).await
    }

    pub fn turn<T>(&self, f: impl FnOnce() -> T) -> T {
        let (result, reading) = sample(f);
        match reading {
            Some(reading) => {
                self.maximum.fetch_max(reading.bytes, Relaxed);
                self.thread_maximum.fetch_max(reading.thread_bytes, Relaxed);
                self.incomplete.fetch_or(reading.saturated, Relaxed);
            }
            None => self.incomplete.store(true, Relaxed),
        }
        self.samples.fetch_add(1, Relaxed);
        result
    }

    pub fn summary(&self) -> (usize, usize, usize, bool) {
        (
            self.maximum.load(Relaxed),
            self.thread_maximum.load(Relaxed),
            self.samples.load(Relaxed),
            self.incomplete.load(Relaxed),
        )
    }
}

#[derive(Clone, Copy)]
struct Sample {
    bytes: usize,
    thread_bytes: usize,
    saturated: bool,
}

const GAP: usize = 256; // Leave the ABI red zone and the probe's call slots unpainted.

#[track_caller]
pub fn stack<T>(name: &str, level: Level, limit: usize, f: impl FnOnce() -> T) -> (T, Verdict) {
    let (value, reading) = sample(f);
    let metric = Metric {
        unit: "painted stack bytes",
        observed: reading.map_or(0, |s| s.bytes),
        limit,
    };
    let verdict = match reading {
        Some(s) if s.bytes > limit => Verdict::Over,
        Some(s) if !s.saturated && limit >= GAP => compare(&metric),
        _ => Verdict::Inconclusive,
    };
    enforce(name, level, verdict, |out| {
        use std::fmt::Write;
        if reading.is_some() {
            let _ = write!(out, "\n{metric}");
        } else {
            let _ = write!(out, "\nno supported stack sample (limit {limit})");
        }
    });
    (value, verdict)
}

#[cfg(all(
    not(miri),
    any(target_os = "linux", target_os = "macos"),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
use native::sample;

#[cfg(not(all(
    not(miri),
    any(target_os = "linux", target_os = "macos"),
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
fn sample<T>(f: impl FnOnce() -> T) -> (T, Option<Sample>) {
    (f(), None)
}

#[cfg(all(
    not(miri),
    any(target_os = "linux", target_os = "macos"),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
mod native {
    use super::{Sample, GAP};
    use std::{arch::asm, cell::OnceCell};

    const WINDOW: usize = 128 << 10;
    const RESERVE: usize = 64 << 10; // Keep off guard pages, including signal frames during the scan.
    const PAINT: u64 = 0x51ce_8ea9_719d_c4f2;

    thread_local! {
        static BOUNDS: OnceCell<Option<(usize, usize)>> = const { OnceCell::new() };
    }

    #[cfg(target_os = "macos")]
    fn bounds() -> Option<(usize, usize)> {
        // SAFETY: these pthread APIs accept the current live pthread; no pointers are dereferenced.
        unsafe {
            let me = libc::pthread_self();
            let top = libc::pthread_get_stackaddr_np(me).addr();
            let floor = top.checked_sub(libc::pthread_get_stacksize_np(me))?;
            Some((floor, top))
        }
    }

    #[cfg(target_os = "linux")]
    fn bounds() -> Option<(usize, usize)> {
        // SAFETY: getattr initializes attr on success. The accessors write to local out parameters;
        // destroy runs once for each initialized attr and does not destroy the pthread.
        unsafe {
            let mut attr = std::mem::MaybeUninit::uninit();
            if libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr()) != 0 {
                return None;
            }
            let mut attr = attr.assume_init();
            let (mut base, mut size, mut guard) = (std::ptr::null_mut(), 0, 0);
            let ok = libc::pthread_attr_getstack(&attr, &mut base, &mut size) == 0
                && libc::pthread_attr_getguardsize(&attr, &mut guard) == 0;
            libc::pthread_attr_destroy(&mut attr);
            (ok && size > guard).then(|| {
                let base = base.addr();
                (base.saturating_add(guard), base.saturating_add(size))
            })
        }
    }

    #[inline(never)]
    fn invoke<T>(f: impl FnOnce() -> T) -> T {
        f()
    }

    #[inline(never)]
    pub fn sample<T>(f: impl FnOnce() -> T) -> (T, Option<Sample>) {
        let Some((floor, top)) = BOUNDS.with(|slot| *slot.get_or_init(bounds)) else {
            return (f(), None);
        };
        let sp: usize;
        #[cfg(target_arch = "aarch64")]
        // SAFETY: read only the current stack pointer.
        unsafe {
            asm!("mov {sp}, sp", sp = out(reg) sp, options(nomem, nostack, preserves_flags))
        };
        #[cfg(target_arch = "x86_64")]
        // SAFETY: read only the current stack pointer.
        unsafe {
            asm!("mov {sp}, rsp", sp = out(reg) sp, options(nomem, nostack, preserves_flags))
        };
        let high = sp.saturating_sub(GAP) & !15;
        let low = high.saturating_sub(WINDOW);
        if sp > top || low < floor.saturating_add(RESERVE) {
            return (f(), None);
        }
        // SAFETY: this inactive, aligned interval is below the red zone and above the pthread's
        // guard. The assembly reserves it before access and restores SP before calling Rust.
        unsafe { paint(low, high) };
        let value = invoke(f);
        // SAFETY: the synchronous call returned to this same frame; the interval is inactive again.
        let first = unsafe { scan(low, high) };
        (
            value,
            Some(Sample {
                bytes: if first == high { 0 } else { sp - first },
                thread_bytes: top - if first == high { sp } else { first },
                saturated: first == low,
            }),
        )
    }

    #[cfg(target_arch = "aarch64")]
    #[inline(always)]
    unsafe fn paint(low: usize, high: usize) {
        // SAFETY: caller supplies the inactive interval; all writes stay in it and SP is restored.
        unsafe {
            asm!(
                "mov {saved}, sp", "mov sp, {low}",
                "2:", "str {paint}, [{cursor}, #-8]!", "cmp {cursor}, {low}", "b.ne 2b",
                "mov sp, {saved}", saved = out(reg) _, low = in(reg) low,
                cursor = inout(reg) high => _, paint = in(reg) PAINT,
            )
        };
    }

    #[cfg(target_arch = "aarch64")]
    #[inline(always)]
    unsafe fn scan(low: usize, high: usize) -> usize {
        let first;
        // SAFETY: caller supplies the initialized interval; all reads stay in it and SP is restored.
        unsafe {
            asm!(
                "mov {saved}, sp", "mov sp, {cursor}",
                "2:", "ldr {word}, [{cursor}]", "cmp {word}, {paint}", "b.ne 3f",
                "add {cursor}, {cursor}, #8", "cmp {cursor}, {high}", "b.ne 2b",
                "3:", "mov sp, {saved}", saved = out(reg) _, cursor = inout(reg) low => first,
                high = in(reg) high, word = out(reg) _, paint = in(reg) PAINT,
            )
        };
        first
    }

    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    unsafe fn paint(low: usize, high: usize) {
        // SAFETY: caller supplies the inactive interval; all writes stay in it and RSP is restored.
        unsafe {
            asm!(
                "mov {saved}, rsp", "mov rsp, rdi", "rep stosq", "mov rsp, {saved}",
                saved = out(reg) _, inout("rdi") low => _, inout("rcx") (high - low) / 8 => _, in("rax") PAINT,
            )
        };
    }

    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    unsafe fn scan(low: usize, high: usize) -> usize {
        let first;
        // SAFETY: caller supplies the initialized interval; all reads stay in it and RSP is restored.
        unsafe {
            asm!(
                "mov {saved}, rsp", "mov rsp, rdi", "repe scasq", "jz 2f", "sub rdi, 8", "2:", "mov rsp, {saved}",
                saved = out(reg) _, inout("rdi") low => first, inout("rcx") (high - low) / 8 => _, in("rax") PAINT,
            )
        };
        first
    }
}
