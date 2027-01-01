"""Two-thread cuts of release code. Run from the root after bootstrap.sh --herd."""
from itertools import zip_longest
from pathlib import Path
import re
import subprocess
import tempfile


R = Path('crates/ritsu/src')
C = Path('crates/ritsu-core-proto/src')
HOME = Path('.tools/weak/herdtools7-7.58')


CORE = C.parent.parent / "ritsu/src/core"


def op(path, anchor, receiver, method=None, **bindings):
    """Select one production call, binding the receiver and local operands only."""
    text = path.read_text()
    if method:
        text = text.split(f'fn {method}(')[1].split('\n    }')[0]
    lines = [line for line in text.splitlines() if anchor in line]
    if len(set(line.strip() for line in lines)) != 1:
        raise ValueError((path, anchor, lines))
    line = lines[0]
    call = re.search(r'\.(?:store|load|fetch_or|fetch_and|fetch_add|fetch_sub|swap|compare_exchange)\(|\bfence\(',
                     line[line.index(anchor):])
    start = line.index(anchor) + call.start()
    depth = 0
    for end in range(line.index('(', start), len(line)):
        depth += (line[end] == '(') - (line[end] == ')')
        if depth == 0:
            break
    call = line[start:end + 1].replace(' $(, $proof)*', '')
    for name, value in bindings.items():
        if name not in call:
            raise ValueError((name, call))
        call = call.replace(name, value)
    return receiver + call


def cases():
    # Store buffering: no returns, no other work or owners, initially both words zero.
    vacancy = R / 'runtime/vacancy.rs'
    returns = R / 'runtime/return_handshake.rs'
    release, register = [line.strip() for line in vacancy.read_text().splitlines()
                         if line.strip().startswith('fence(')]
    waiting = op(vacancy, 'waiting.store(', 'x', **{'queue.parked.len()': '1'})
    check = op(returns, 'pending.load(', 'y')
    credit = op(returns, 'pending.fetch_add(1,', 'y')
    for name, method in [('vacancy', 'released'), ('offered', 'offered')]:
        load = op(vacancy, 'waiting.load(', 'x', method)
        yield name, 'Usize', 'Usize', f'{waiting}; {register} {check}', f'{credit}; {release} {load}', 'sb'

    bits = R / 'runtime.rs'
    publish = op(bits, '].fetch_or(', 'x', **{'1 << (id % WORD)': '1'})
    barrier = op(bits, 'fence(', '')
    peers = op(bits, '].load(', 'y')
    step = f'{publish}; {barrier}; {peers}'
    peer = re.sub(r'\b[xy]\b', lambda m: 'y' if m[0] == 'x' else 'x', step)
    yield 'discovery', 'Usize', 'Usize', step, peer, 'sb'

    # One deadline advances while worker zero claims the event role. Normalize
    # the previous deadline to 0 and the new value to 1 (no time arithmetic).
    marks = C / 'marks.rs'
    timers = C / 'timers.rs'
    write = op(timers, 'self.slot.store(', 'x', value='1')
    waiter = op(marks, 'self.role.load(', 'y', 'waiter')
    claim = op(CORE / 'mark_steps.rs', 'word.compare_exchange(0,', 'y', **{'worker + 1': '1'})
    scan = op(timers, 'first.load(', 'x')
    yield 'alarm', 'U64', 'Usize', f'{write}; {waiter}', f'let _ = {claim}; {scan}', 'sb'

    # Rest::begin(quiet) vs attend -> awake -> disturb, unparked token.
    park = R / 'io/parker.rs'
    worker = R / 'io/worker.rs'
    begin, disturb = [line.strip() for line in park.read_text().splitlines() if line.strip().startswith('fence(')]
    rest = op(park, 'self.0.store(true', 'x')
    quiet = op(worker, 'attended.load(', 'y')
    attend = op(worker, 'attended.store(true', 'y')
    notice = op(park, 'self.0.load(', 'x', 'disturb')
    yield 'watchdog', 'Bool', 'Bool', f'{rest}; {begin} {quiet}', f'{attend}; {disturb} {notice}', 'sb'

    # Message passing. x is a witness for earlier writes, y is the actual flag.
    for name, path, store, load in [
        ('cursor', R / 'fs/cursor.rs', 'shared.store(', 'shared.load('),
        ('clock', R / 'io/test_clock.rs', 'woken.store(', 'woken.swap('),
        ('stop', R / 'io/readiness_steps.rs', 'flag.store(', 'flag.load('),
        ('failure', R / 'worker_error_steps.rs', 'flag.store(', 'flag.load('),
        ('term', C / 'term.rs', 'self.over.store(', 'self.over.load('),
        ('driver', C / 'driver.rs', 'closed.store(', 'if self.closed.load('),
    ]:
        send = op(path, store, 'y')
        read = op(path, load, 'y')
        yield name, 'Bool', 'Bool', f'x.store(true, Relaxed); {send}', f'({read}, x.load(Relaxed))', 'mp'

    for name, path, store, load in [
        ('look', worker, 'looks.fetch_add(', 'looks.load('),
        ('busy', C / 'probe.rs', 'busy.fetch_add(', 'busy.load('),
        ('place', worker, 'place.store(', 'place.load('),
    ]:
        send = op(path, store, 'y').replace('(place,', '(1,')
        read = op(path, load, 'y')
        yield name, 'Usize', 'Usize', f'x.store(1, Relaxed); {send};', f'({read}, x.load(Relaxed))', 'mp'

    # The owner chooses plain sleep before publishing PARKED. A notifier
    # that replaces PARKED (1) must see that choice. No second sleep.
    plain = R / 'io/plain.rs'
    token = R / 'io/token_access.rs'
    choose = op(plain, 'chosen.store(', 'x', here='true')
    chosen = op(plain, '!self.chosen.load(', 'x')
    constants = dict(re.findall(r'const (\w+): u8 = (\d+);', park.read_text()))
    prepare = op(token, '$cell.compare_exchange(', 'y', EMPTY=constants['EMPTY'], PARKED=constants['PARKED'])
    notify = op(token, '$cell.swap(', 'y', **{'$next': constants['NOTIFIED']})
    yield 'plain', 'Bool', 'U8', f'{choose}; let _ = {prepare};', f'({notify}, {chosen})', 'mp'

    seat = CORE / 'token.rs'
    sleep = CORE / 'sleep.rs'
    constants = dict(re.findall(r'const (\w+): u8 = (\d+);', seat.read_text()))
    bed = op(sleep, 'bed.store(', 'x', in_queue='true')
    find = op(sleep, 'bed.load(', 'x')
    park_seat = op(seat, 'word.compare_exchange(', 'y', EMPTY=constants['EMPTY'], PARKED=constants['PARKED'])
    ring = op(seat, 'word.swap(NOTIFIED', 'y', NOTIFIED=constants['NOTIFIED'])
    yield 'seat', 'Bool', 'U8', f'{bed}; let _ = {park_seat};', f'({ring}, {find})', 'mp'

    # Relaxed data: visibility only *after* handoff (mutex or ownership transfer).
    for name, path, store, load, kind, args in [
        ('timed', R / 'timed/condvar.rs', 'timed.store(true', 'timed.load(', 'Bool', {}),
        ('root', R / 'executor.rs', 'announced.store(true', 'announced.load(', 'Bool', {}),
        ('channel', R / 'occupancy_steps.rs', 'slot.store(', 'slot.load(', 'Bool', {'occupied': 'true'}),
        ('occupancy', R / 'io/occupancy_access.rs', 'self.0.store(', 'self.0.load(', 'Usize', {'registered': '1'}),
        ('slot', C / 'runtime.rs', 'task.header().slot.store(', 'let place = self.slot.load(', 'U32', {'slot': '1'}),
        ('queued', C / 'runtime.rs', 'queued.store(', 'workers[me].queued.load(', 'Usize', {'self.queue.len()': '1'}),
        ('movable', C / 'runtime.rs', 'movable.store(', 'workers[me].movable.load(', 'Usize', {'self.queue.movable()': '1'}),
        ('pinned', C / 'runtime.rs', 'count.store(pinned.len()', 'if worker.pinned.load(', 'Usize', {'pinned.len()': '1'}),
        ('turns', C / 'runtime.rs', 'turns.store(turn,', 'let turn = worker.turns.load(', 'U32', {'turn,': '1,'}),
        ('backoff', R / 'channel_hint.rs', 'misses.store(miss_count', 'misses.load(', 'U16', {'miss_count(misses)': '1'}),
        ('shared', C / 'source.rs', 'shared.store(', 'if self.shared.load(', 'Bool', {}),
        ('promoted', C / 'source.rs', 'promoted.store(', '!self.promoted.load(', 'Bool', {}),
    ]:
        send = op(path, store, 'x', **args)
        read_path = CORE / 'source/attempt.rs' if name == 'promoted' else path
        read = op(read_path, load, 'x')
        yield name, kind, 'Bool', f'{send}; y.store(true, Release)', f'(y.load(Acquire), {read})', 'mp'


def compile_cuts(directory, arch):
    source = ['use std::sync::atomic::{*, Ordering::*};']
    for name, x, y, first, second, test in cases():
        for side, body in enumerate([first, second]):
            result = [x, y][1 - side] if test == 'sb' else ('()' if not side else f'({y}, {x})')
            result = result.lower()
            for weak in [False, True]:
                code = body
                if weak:
                    code = re.sub(r'fence\(Ordering::SeqCst\);', '', code)
                    code = re.sub(r'SeqCst|Release|Acquire|AcqRel', 'Relaxed', code)
                source.append(f'#[no_mangle] pub fn {name}_{side}_{int(weak)}(x:&Atomic{x}, y:&Atomic{y}) -> {result} {{ {code} }}')
    asm = directory / (arch + '.s')
    flags = ['-Ctarget-feature=+lse'] if arch == 'aarch64' else []
    subprocess.run(['rustc', '+stable', '--edition=2021', '--crate-type=lib', '-O', '--emit=asm',
                    '--target', arch + '-unknown-linux-gnu', *flags, '-o', asm, '-'],
                   text=True, input='\n'.join(source), check=True)
    return asm.read_text()


def instructions(asm, symbol):
    alias = re.search(rf'(?m)^{symbol} = (\w+)$', asm)
    if alias:
        symbol = alias[1]
    body = asm.split(f'\n{symbol}:\n')[1].split('\n.Lfunc_end')[0]
    return [' '.join(line.split()) for line in body.splitlines()
            if line.strip() and not line.strip().startswith('.') and not line.strip().startswith('ret')]


def litmus(asm, arm, name, weak, test):
    label = name + ('_weak' if weak else '_real')
    arch = 'AArch64' if arm else 'X86_64'
    init = '0:X0=x; 0:X1=y; 1:X0=x; 1:X1=y;' if arm else ''
    threads, reads = [], []
    for side in (0, 1):
        code = instructions(asm, f'{name}_{side}_{int(weak)}')
        thread = []
        for line in code:
            # Observe the loaded registers directly, before ABI bool conversions.
            if arm:
                if line.startswith(('cmp ', 'cset ', 'mov w0,', 'mov x0,')):
                    continue
                load = re.fullmatch(r'(?:ldar|ldr|swp(?:al)?)[bh]? (?:w(?:8|zr), )?[wx](\d+), \[x[01]\]', line)
                if load:
                    reads.append(f'{side}:X{load[1]}')
                line = line.upper()
            else:
                if line.startswith(('testb ', 'setne ')):
                    continue
                line = line.replace('(%rdi)', '(x)').replace('(%rsi)', '(y)').replace('-64(%rsp)', f'(stack{side})')
                # herd7 rejects LOCK OR. OR 0 on private scratch is XOR 0;
                # OR 1 is XOR 1 only for these initially zero, single-writer bits.
                line = line.replace('lock orl $0, (stack', 'lock xorl $0, (stack')
                if name == 'discovery':
                    line = line.replace('lock orq $1,', 'lock xorq $1,')
                load = re.fullmatch(r'mov\w+ \([xy]\), %[er]([acd])x', line)
                if load:
                    reads.append(f'{side}:r{load[1]}x')
                if side and test == 'mp' and line.startswith('xchg'):
                    reads.append('1:rax')
                line = re.sub(r'movzbl (\([xy]\)), %e(.)x', r'movb \1, %\2l', line)
                line = line.replace('movzwl (x), %edx', 'movw (x), %dx')
                line = re.sub(r'(cmpxchg[bq]) (%\w+), \(y\)', r'\1 (y), \2', line)
            thread.append(line)
        threads.append(thread)
    token, payload = reads
    bad = f'{token}={int(test == "mp")} /\\ {payload}=0'
    rows = '\n'.join(f'{a} | {b};' for a, b in zip_longest(*threads, fillvalue=''))
    return f'{arch} {label}\n{{{init}}}\nP0 | P1;\n{rows}\nexists ({bad})\n'


def run(directory, arch):
    asm = compile_cuts(directory, arch)
    arm = arch == 'aarch64'
    model = 'aarch64.cat' if arm else 'x86tso-mixed.cat'
    expected = {}
    files = []
    for name, _, _, _, _, test in cases():
        for weak in [False, True]:
            text = litmus(asm, arm, name, weak, test)
            label = text.split()[1]
            file = directory / (label + '.litmus')
            file.write_text(text)
            files.append(file)
            # TSO still orders message passing and locked RMWs.
            exposed = weak and (arm or (test == 'sb' and name != 'discovery'))
            expected[label] = 'Sometimes' if exposed else 'Never'
    cmd = [HOME / '_build/default/herd/herd.exe', '-set-libdir', HOME / 'herd/libdir', '-model', model]
    out = subprocess.run([*cmd, *files], text=True, capture_output=True)
    if out.returncode or out.stderr:
        raise SystemExit(out.stderr or out.stdout or 'herd7 failed')
    results = dict(re.findall(r'^Observation (\w+) (\w+)', out.stdout, re.M))
    for label, want in expected.items():
        if results.get(label) != want:
            print((directory / (label + '.litmus')).read_text())
            raise SystemExit(f'{model} {label}: expected {want}, got {results.get(label)}')
        if label.endswith('_weak'):
            print(f'{model}: {label[:-5]} Never; weakened {want}')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as tmp:
        for target in ('aarch64', 'x86_64'):
            run(Path(tmp), target)
