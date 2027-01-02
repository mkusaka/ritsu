#!/usr/bin/env bash
# Show that a change leaves the machine code of a normal build alone.
#   bash scripts/same-code.sh BASE [proto]
# builds one small release program (or the prototype echo server) with the sources of BASE and with the working
# tree, at the same path, and compares symbols and instructions. Addresses are
# masked and constants are kept. Moved source lines only change the panic
# locations in the data, which are not compared.
set -euo pipefail
cd "$(dirname "$0")/.."
base=${1:?usage: same-code.sh BASE [proto]}
subject=${2:-}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/app/src"
cp Cargo.lock "$work/app/"
cat >"$work/app/Cargo.toml" <<'EOF'
[workspace]
[package]
name = "app"
version = "0.0.0"
edition = "2021"
[dependencies]
ritsu = { path = "../repo/crates/ritsu" }
verus-memory = { path = "../repo/crates/verus-memory" }
[profile.release]
codegen-units = 1
EOF
cat >"$work/app/src/main.rs" <<'EOF'
use ritsu::{channel, LocalExecutor};
fn main() {
    let (tx, rx) = channel::bounded::<u64>(1);
    let (big, mut out) = channel::mpsc::bounded::<String>(8);
    let worker = std::thread::spawn(move || {
        while let Ok(n) = rx.recv_blocking() {
            println!("{n}");
        }
    });
    LocalExecutor::new().run_until(async move {
        for n in 0..9 {
            tx.send(n).await.unwrap();
            let _ = big.try_send(n.to_string());
        }
        drop(big);
        while let Ok(text) = out.recv().await {
            println!("{text}");
        }
    });
    worker.join().unwrap();
    let (send, answer) = ritsu::channel::oneshot::channel();
    send.send(1u8).unwrap();
    let pool = ritsu::sync::Semaphore::new(1);
    let lock = ritsu::sync::Mutex::new(0);
    let table = ritsu::sync::RwLock::new(0);
    let signal = ritsu::sync::Notify::new();
    let (all, mut one) = channel::broadcast::channel(2);
    LocalExecutor::new().run_until(async {
        let _permit = pool.acquire().await;
        *lock.lock().await += answer.await.unwrap();
        *table.write().await += *lock.lock().await;
        signal.notify_one();
        signal.notified().await;
        all.send(*table.read().await).unwrap();
        println!("{}", one.recv().await.unwrap());
        let token = ritsu::sync::CancellationToken::new();
        token.cancel();
        token.cancelled().await;
    });
    let runtime = ritsu::runtime::Runtime::new(2, 8).unwrap();
    let mut set = runtime.join_set();
    for n in 0..4u64 {
        set.spawn(async move { n }).unwrap();
    }
    LocalExecutor::new().run_until(async {
        while let Some((_, n)) = set.join_next().await {
            println!("{}", n.unwrap());
        }
    });
    let (mut read, mut write) = channel::pipe::pipe(4);
    LocalExecutor::new().run_until(async {
        let mut bytes = [0; 3];
        println!("{:?}", write.write_all(b"abc").await);
        println!("{:?} {bytes:?}", read.read_exact(&mut bytes).await);
    });
    LocalExecutor::new().run_until(async {
        let limit = std::num::NonZeroUsize::new(2).unwrap();
        println!("{:?}", ritsu::future::buffered((0..5).map(|n| async move { n }), limit).await);
        let sum = ritsu::future::shared(async { 6 * 7 });
        println!("{} {}", sum.clone().await, sum.await);
    });
    LocalExecutor::new().run_until(async {
        let file = ritsu::fs::FileSystem::shared().open("Cargo.toml").await.unwrap();
        println!("{:?}", file.read_owned(vec![0; 4]).await.unwrap());
        println!("{:?}", file.read_vectored_owned(vec![vec![0; 2], vec![0; 3]]).await.unwrap());
        let mut line = [0; 8];
        println!("{:?}", ritsu::stdio::stdin().read(&mut line).await);
    });
    let driver = ritsu::files::Driver::new(ritsu::files::Policy::Blocking, 2).unwrap();
    let file = std::fs::File::open("Cargo.toml").unwrap();
    let read = driver.read_at(file, vec![0; 4], 0).ok().unwrap();
    println!("{}", LocalExecutor::new().run_until(read).is_ok());
    let local = LocalExecutor::new();
    let task = local.spawn_local(async { 5 });
    println!("{:?}", local.run_until(task).ok());
    let limiter = ritsu::time::RateLimiter::new(
        std::num::NonZeroU32::new(2).unwrap(),
        std::time::Duration::from_millis(1),
    );
    LocalExecutor::new().run_until(async {
        for n in 1..4 {
            println!("{:?} {:?}", limiter.try_acquire(n), limiter.acquire(n).await);
        }
    });
    let (tx, mut rx) = verus_memory::tickets::channel();
    for n in 0..9 {
        println!("{:?}", tx.try_send(n));
    }
    println!("{:?} {} {:?}", rx.try_recv(), tx.close(), rx.try_recv());
}
EOF
addresses() {
    if [[ $(uname -sm) == 'Darwin arm64' ]]; then
        # ADRP and its consumer encode one address across two instructions.
        python3 scripts/macho-addresses.py "$1"
    else
        cat
    fi
}
build() {
    find "$work/repo/crates" -name '*.rs' -exec touch {} +
    local program="$work/app/target/release/app"
    if [[ ${subject:-} == proto ]]; then
        cargo +stable build --manifest-path "$work/repo/perf/baseline/Cargo.toml" --target-dir "$work/target" --locked --release --quiet --features proto --bin server
        program="$work/target/release/server"
    else
        (cd "$work/app" && cargo +stable build --release --quiet)
    fi
    nm "$program" | awk '{ print $NF }' | sort >"$work/$1.symbols"
    objdump -d --no-show-raw-insn "$program" | addresses "$program" | sed -E '/file format/d
        s/^ *[0-9a-f]+:?//; s/([^#])0x[0-9a-f]+/\1ADDRESS/g
        s/<[^>]*\+ADDRESS>/<RELATIVE>/g; s/; .*//' >"$work/$1.instructions"
}
mkdir "$work/repo"
git archive "$base" | tar x -C "$work/repo"
build before
rm -rf "$work/repo"
mkdir "$work/repo"
git ls-files -co --exclude-standard | tar c -T - | tar x -C "$work/repo"
build after
result=0
for kind in symbols instructions; do
    if diff "$work/before.$kind" "$work/after.$kind" >"$work/diff"; then
        echo "$kind: $(wc -l <"$work/after.$kind") lines, identical"
    else
        echo "$kind: $(grep -c '^[<>]' "$work/diff") lines differ"
        head -20 "$work/diff"
        result=1
    fi
done
exit "$result"
