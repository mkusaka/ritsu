"""Count Rust atomic and Linux mutex operations, never time this build."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

from help_cost import cut

OPS = ('load', 'swap', 'add', 'sub', 'compare_exchange', 'compare_exchange_weak',
       'and', 'nand', 'or', 'xor', 'max', 'min', 'umax', 'umin', 'lock', 'try_lock', 'driver_claim',
       'queue_local', 'queue_peer', 'queue_fence', 'queue_visit')


def probes(library):
    core = library / 'core/src/sync/atomic.rs'
    text = core.read_text()
    # Insert on the intrinsic side of all wrappers, including Arc and Waker.
    for i, op in enumerate(OPS[:OPS.index('lock')]):
        pattern = rf'const unsafe fn atomic_{op}<[^{{]*\{{'
        match, = re.finditer(pattern, text)
        code = f'count_site({i});' if i else 'if let SeqCst = order { count_site(0); }'
        text = text[:match.end()] + ' ' + code + text[match.end():]
    core.write_text(text + '''
#[doc(hidden)]
#[stable(feature = "rust1", since = "1.0.0")]
#[rustc_const_unstable(feature = "const_atomic", issue = "160078")]
#[inline(always)]
pub const fn count_site(op: u32) {
    #[inline(always)]
    fn runtime(op: u32) {
        unsafe extern "C" { safe fn atomic_site(op: u32); }
        atomic_site(op);
        compiler_fence(SeqCst);
    }
    const fn compiletime(_: u32) {}
    intrinsics::const_eval_select((op,), compiletime, runtime);
}
''')
    mutex = library / 'std/src/sys/sync/mutex/futex.rs'
    cut(mutex, '            self.lock_contended();\n        }', '''            self.lock_contended();
        }
        crate::sync::atomic::count_site(14);''')
    attempt = 'self.futex.compare_exchange(UNLOCKED, LOCKED, Acquire, Relaxed).is_ok()'
    cut(mutex, attempt, f'''let ok = {attempt};
        if ok {{ crate::sync::atomic::count_site(15); }}
        ok''')


def counted(tree, cargo, target, library, check):
    copy = tree / 'library'
    shutil.copytree(library, copy)
    probes(copy)
    home = tree / 'perf/baseline'
    # Each driver has an exclusive claim outside std::sync::Mutex. Count wins, not attempts.
    meta = json.loads(subprocess.check_output([*cargo, 'metadata', '--locked', '--format-version=1'], cwd=home))
    package, = [p for p in meta['packages'] if p['name'] == 'tokio']
    assert package['version'] == '1.55.0'
    tokio = tree / 'tokio-1.55.0'
    shutil.copytree(Path(package['manifest_path']).parent, tokio)
    mark = 'std::sync::atomic::count_site(16);'
    cut(tokio / 'src/util/try_lock.rs', 'Some(LockGuard {', mark + ' Some(LockGuard {')
    claim = 'mark_claim(&mut &self.role, me.worker)'
    cut(tree / 'crates/ritsu-core-proto/src/marks.rs', claim, f'let won = {claim}; if won {{ {mark} }} won')
    queue = tree / 'crates/ritsu-core-proto/src/runtime/queue'
    if queue.is_dir():
        cut(queue / 'access.rs', 'let release = ReleaseVisit {',
            'std::sync::atomic::count_site(if owner.is_some() { 17 } else { 18 }); let release = ReleaseVisit {')
        reserve = queue / 'reserve.rs'
        text = reserve.read_text()
        assert text.count('fence(SeqCst);') == 2
        reserve.write_text(text.replace('fence(SeqCst);', 'fence(SeqCst); std::sync::atomic::count_site(19);'))
    server = home / 'src/bin/server.rs'
    cut(server, 'fn main() {', '''fn main() {
        if std::env::args().nth(1).as_deref() == Some("verify") {
                use std::sync::atomic::{self, Ordering::SeqCst};
                let word = AtomicU64::new(0);
                let mutex = std::sync::Mutex::new(());
                atomic::count_site(102);
                word.fetch_add(1, Relaxed);
                assert_eq!(word.load(SeqCst), 1);
                assert_eq!(word.load(Relaxed), 1);
                assert!(word.compare_exchange(0, 1, SeqCst, SeqCst).is_err());
                let guard = mutex.lock().unwrap();
                assert!(mutex.try_lock().is_err());
                drop(guard);
                drop(mutex.try_lock().unwrap());
                atomic::count_site(101);
                return;
        }''')
    cut(server, '            "quit" => break,', '''            "start" => {
                std::sync::atomic::count_site(100);
                println!("started");
            }
            "stop" => {
                std::sync::atomic::count_site(101);
                println!("stopped");
            }
            "quit" => break,''')
    cut(home / '../multicore/client.rs', '    seen\n}', '    std::mem::forget(peers);\n    seen\n}')
    cut(home / '../multicore/client.rs', '    say("done");', '''    say("done");
    io::stdin().lock().read_line(&mut line).unwrap();''')
    obj = tree / 'atomic_sites.o'
    # Match the counted Rust sysroot: it does not supply the outlined GCC helpers.
    subprocess.run(['cc', '-O2', '-std=c11', '-march=armv8-a+lse', '-mno-outline-atomics',
                    '-c', Path(__file__).with_suffix('.c'), '-o', obj], check=True)
    assert '__aarch64_' not in subprocess.check_output(['nm', '-u', obj], text=True)
    rebuild(tree, cargo, target, check)
    if not check:
        subprocess.run([*cargo, 'build', '--release', '--locked', '--bin', 'multicore_client'], cwd=home, check=True)


def rebuild(tree, cargo, target, check):
    """Recompile a patched runtime with the same counted std and probes."""
    home, copy, tokio, obj = tree / 'perf/baseline', tree / 'library', tree / 'tokio-1.55.0', tree / 'atomic_sites.o'
    flags = f'-Ctarget-feature=+lse,-outline-atomics -Crelocation-model=static -Clink-arg={obj}'
    env = os.environ | dict(__CARGO_TESTS_ONLY_SRC_ROOT=str(copy), RUSTC_BOOTSTRAP='1', RUSTFLAGS=flags,
                            CARGO_PROFILE_RELEASE_DEBUG='2', CARGO_PROFILE_RELEASE_STRIP='none')
    subprocess.run([*cargo, '--config', f'paths=["{tokio}"]', 'check' if check else 'build',
                    '--release', '--locked', '--target', target, '--target-dir', tree / 'count',
                    '-Zbuild-std=std,panic_unwind', '--bin', 'server',
                    '--features', 'proto-candidate'], cwd=home, env=env, check=True)
    if not check:
        shutil.copy2(tree / 'count' / target / 'release/server', tree / 'counted')


def symbolize(binary, raw):
    rows = [line.split() for line in raw.read_text().splitlines()]
    addresses = [row[0] for row in rows]
    listing = subprocess.check_output(['addr2line', '-aifC', '-e', binary, *addresses], text=True)
    frames = re.split('(?m)^0x[0-9a-f]+\n', listing)[1:]
    counts = {op: 0 for op in OPS}
    with raw.with_suffix('.sites').open('w') as out:
        for (pc, index, value), stack in zip(rows, frames, strict=True):
            op = OPS[int(index)]
            counts[op] += int(value)
            print(pc, op, value, file=out)
            print(stack, end='', file=out)
    assert re.search(r'\.rs:[1-9]', listing), 'missing source lines in counted server'
    assert counts['lock'] and counts['compare_exchange'] and counts['swap']
    return counts
