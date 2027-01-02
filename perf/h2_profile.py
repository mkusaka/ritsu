"""Linux server-only diagnostic for h2.py --native --profile. No scoring."""
from collections import Counter
import os
import re
import signal
import subprocess


# perf script prints leaf first. Stop at the first recognized frame, not the
# executor at the root of every task. Never charge kernel work to its caller.
KERNEL = {
    'kernel wake and scheduling': r'sched|wake|futex|switch|pick_next|finish_task|try_to_wake|enqueue_task|dequeue_task',
    'kernel network': r'tcp|sock|skb|inet|netif|ip6?_|ipv[46]|loopback|sendmsg|recvmsg|sendto|recvfrom|napi|ep_poll',
}
USER = {
    'copies': r'memcpy|memmove|copy_from_slice|copy_nonoverlapping|copy_to_slice|h2gate::added_copy',
    'allocation': r'malloc|calloc|realloc|\bfree\b|_free|rust_(de)?alloc|alloc::alloc::|RawVec',
    'crypto': r'\bring::|ring_core|aws_lc|aes|gcm|ghash|chacha|poly1305|rustls::crypto',
    'budget and mailbox': r'h2::(mail|ledger|locked|charges|settlement|slot)::|::(Budget|Charge|Mail)::',
    'handler side': r'h2bench::(native_reply|reply|Payload)|h2gate::(native|reply)|RequestExchange|h2::(api|Endpoint)::|H2Stream|PipeToSendStream|hyper::body::',
    'HTTP/2 driver': r'\bh2::|ritsu_http(_proto)?::h2|hyper::proto::h2|hpack',
    'runtime scheduling': r'(ritsu|ritsu_core_proto|tokio)::(runtime|executor|task|sched|wake|park|coop|sync|notify|mailbox)|::(Waker|RawWaker)::',
}
GROUPS = (*KERNEL, 'kernel other', *USER, 'other')


def classify(frames):
    kernel = 'kernel' in frames[0][1] or 'vmlinux' in frames[0][1]
    for symbol, dso in frames:
        if kernel and 'kernel' not in dso and 'vmlinux' not in dso:
            break
        for group, pattern in (KERNEL if kernel else USER).items():
            if re.search(pattern, symbol, re.I):
                return group
    return 'kernel other' if kernel else 'other'


def summarize(text, flat, pid):
    groups, leaves = Counter(), Counter()
    # Both passes traverse the same recording in timestamp order. An empty
    # call chain still has a sampled IP in the pass without unwinding.
    samples = re.split(r'\n\s*\n', text.strip())
    ips = (line for line in flat.splitlines() if line.strip())
    for block, ip in zip(samples, ips, strict=True):
        owner, stack = (block.split(None, 1) + [''])[:2]
        leaf_pid, leaf = ip.split(None, 1)
        if leaf_pid != str(pid):
            raise ValueError('unexpected leaf: ' + ip[:160])
        if not stack:
            stack = leaf
        frames = re.findall(r'^\s*[0-9a-f]+\s+(.+) \((.+)\)\s*$', stack, re.M)
        if owner != str(pid) or not frames or len(frames) != len(stack.splitlines()):
            raise ValueError('unexpected perf sample: ' + block[:160])
        groups[classify(frames)] += 1
        leaves[frames[0][0]] += 1
    return groups, leaves


def counters(text, n):
    values = {}
    for line in text.splitlines():
        fields = line.strip().split(';')
        if len(fields) >= 3:
            value, _, event = fields[:3]
            if value.startswith('<') and event in ('cycles', 'instructions'):
                continue
            values[event] = float(value) / n
    for event in ('context-switches', 'syscalls:sys_enter_futex', 'raw_syscalls:sys_enter'):
        if event not in values:
            raise ValueError('missing ' + event + ': ' + text)
    values['other syscalls'] = values['raw_syscalls:sys_enter'] - sum(
        count for name, count in values.items() if name.startswith('syscalls:sys_enter_'))
    return values


class Profile:
    def __init__(self, folder, stack):
        self.stack = stack
        self.data = folder / 'perf.data'
        self.stats = folder / 'stat'

    def attach(self, pid, mode, *args):
        # Only stat needs tracefs access for syscall event IDs. Keep stacks unprivileged.
        prefix = ['sudo', '-n'] if mode == 'stat' else []
        proc = subprocess.Popen([*prefix, 'perf', mode, '-p', str(pid), '-D', '-1',
                                 '--control', 'fd:0,1', *args],
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.stack.enter_context(proc)
        if mode == 'record':
            self.stack.callback(proc.kill)
        return proc

    @staticmethod
    def control(proc, command):
        proc.stdin.write(command + b'\n')
        proc.stdin.flush()
        if os.read(proc.stdout.fileno(), 16).rstrip(b'\n\0') != b'ack':
            raise RuntimeError('perf did not acknowledge ' + command.decode())

    def start(self, pid):
        self.pid = pid
        events = 'context-switches,raw_syscalls:sys_enter'
        # epoll_wait is absent on arm64; expand just the wait family present.
        calls = ('futex', 'epoll_*wait*', 'read', 'readv', 'recvfrom', 'recvmsg',
                 'write', 'writev', 'sendto', 'sendmsg', 'sched_yield')
        events += ''.join(',syscalls:sys_enter_' + name for name in calls)
        probe = subprocess.run(['perf', 'stat', '-x', ';', '-e', 'cycles,instructions', 'true'],
                               capture_output=True, text=True)
        if not probe.returncode and '<not' not in probe.stderr:
            events += ',cycles,instructions'
        self.stats.touch()
        # Exit tracepoints count EAGAIN only; they are not additional entries.
        empty = [arg for name in ('read', 'readv', 'recvfrom', 'recvmsg')
                 for arg in ('-e', 'syscalls:sys_exit_' + name, '--filter', 'ret == -11')]
        self.stat = self.attach(pid, 'stat', '-x', ';', '-o', self.stats, '-e', events, *empty)
        # Fixed CPU-time periods give equally weighted samples even without a PMU.
        self.record = self.attach(pid, 'record', '-o', self.data, '-e', 'cpu-clock',
                                  '-c', '500000', '--call-graph', 'dwarf,8192', '-m', '128')
        self.control(self.stat, b'enable')
        self.control(self.record, b'enable')

    def stop(self):
        self.control(self.record, b'disable')
        self.control(self.stat, b'disable')
        self.record.send_signal(signal.SIGINT)
        if self.record.wait(timeout=15) not in (0, -signal.SIGINT, 130):
            raise RuntimeError('perf record failed')

    def report(self, n, cpu_us):
        # sample() has reaped the server. Attached stat exits with its target.
        if self.stat.wait(timeout=15):
            raise RuntimeError('perf stat failed')
        values = counters(self.stats.read_text(), n)
        if not {'cycles', 'instructions'} <= values.keys():
            print('hardware counters unavailable; using cpu-clock')
        print('per request:', values)
        script = ['perf', 'script', '-i', self.data, '--show-lost-events', '-F']
        text = subprocess.check_output([*script, 'pid,ip,sym,dso'], text=True)
        flat = subprocess.check_output([*script, 'pid,ip,sym,dso', '--hide-call-graph'], text=True)
        groups, leaves = summarize(text, flat, self.pid)
        total = groups.total()
        # Check the actual recording independently of stack parsing and unwinding.
        owners = subprocess.check_output([*script, 'pid'], text=True).split()
        if owners != [str(self.pid)] * total or total != leaves.total() or cpu_us <= 0:
            raise RuntimeError('lost, foreign or miscounted samples')
        print('recording self-check passed: one group and leaf per server sample')
        print(f'{n} requests, {cpu_us:.3f} server us/request, {total} cpu-clock samples')
        print('group                           share  us/request')
        for group in GROUPS:
            share = groups[group] / total
            print(f'{group:29} {share:7.2%} {share * cpu_us:10.3f}')
        print('top 40 leaf symbols (samples)')
        for symbol, count in leaves.most_common(40):
            print(count, symbol)


def self_check():
    groups, leaves = summarize('''
    42
    ffffffff81000001 tcp_sendmsg ([kernel.kallsyms])
    555555555555 ritsu_http::h2::driver::Driver::run (h2bench)

    42
    7ffa12345678 __memcpy_avx_unaligned (libc.so.6)
    555555555555 h2bench::native_reply (h2bench)

    42
    555555555555 core::sync::atomic::atomic_add (h2bench)
    555555555556 ritsu_http::h2::mail::Budget::reserve (h2bench)
    555555555557 tokio::runtime::task::poll (h2bench)

    42
''', '''
    42 ffffffff81000001 tcp_sendmsg ([kernel.kallsyms])
    42 7ffa12345678 __memcpy_avx_unaligned (libc.so.6)
    42 555555555555 core::sync::atomic::atomic_add (h2bench)
    42 555555555556 aes_gcm (h2bench)
''', 42)
    assert groups == {'kernel network': 1, 'copies': 1, 'budget and mailbox': 1, 'crypto': 1}
    assert leaves.total() == 4 and leaves['tcp_sendmsg'] == leaves['aes_gcm'] == 1
    for symbol, group in [('h2::proto::streams::poll', 'HTTP/2 driver'),
                          ('h2bench::native_reply', 'handler side'),
                          ('ritsu::runtime::poll', 'runtime scheduling'),
                          ('__rust_alloc', 'allocation'), ('aes_gcm', 'crypto'),
                          ('alloc::string::String::new', 'other')]:
        assert classify([(symbol, 'h2bench')]) == group
    assert classify([('try_to_wake_up', '[kernel.kallsyms]')]) == 'kernel wake and scheduling'
    assert classify([('unknown', 'vmlinux'), ('h2::send', 'h2bench')]) == 'kernel other'
    values = counters('12;;context-switches;\n4;;syscalls:sys_enter_futex;\n20;;raw_syscalls:sys_enter;\n'
                      '8;;syscalls:sys_enter_recvfrom;\n4;;syscalls:sys_exit_recvfrom;\n<not supported>;;cycles;', 4)
    assert values == {'context-switches': 3, 'syscalls:sys_enter_futex': 1, 'raw_syscalls:sys_enter': 5,
                      'syscalls:sys_enter_recvfrom': 2, 'syscalls:sys_exit_recvfrom': 1, 'other syscalls': 2}
    print('h2 profile self-check passed')


if __name__ == '__main__':
    self_check()
