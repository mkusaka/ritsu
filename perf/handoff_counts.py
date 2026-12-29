"""Fixed-count macOS loopback diagnostic. Pace inputs; never measure durations."""
import ctypes
from contextlib import ExitStack
from socket import IPPROTO_TCP, TCP_NODELAY, MSG_WAITALL, create_connection
from subprocess import PIPE, Popen
from time import monotonic_ns


REPLIES = 6400
FRAME = bytes(64)
KEYS = ('queue_entries', 'locks', 'cover_locks', 'looks', 'outer_alarm_calls',
        'sleeps', 'lookout_wakes', 'switches', 'direct', 'worker_callbacks', 'original_clones')


def snapshot(server):
    server.stdin.write('counts\n')
    server.stdin.flush()
    result = {}
    for line in server.stdout:
        if line == 'counted\n':
            break
        prefix, key, value = line.split()
        assert prefix == 'count'
        result[key] = int(value)
    else:
        raise RuntimeError('server exited')
    # sys/proc_info.h: PROC_PIDTASKINFO, pti_csw after six u64s and eight i32s.
    info = (ctypes.c_int32 * 24)()
    size = ctypes.sizeof(info)
    assert ctypes.CDLL(None).proc_pidinfo(server.pid, 4, ctypes.c_uint64(0), info, size) == size
    result['switches'] = info[20]
    return result


def exchange(sockets):
    for sock in sockets:
        sock.sendall(FRAME)
    for sock in sockets:
        assert sock.recv(len(FRAME), MSG_WAITALL) == FRAME


def collect(batch, gap_us):
    with Popen(['perf/baseline/target/release/server', 'proto', '2', '64', 'plain'],
               stdin=PIPE, stdout=PIPE, text=True) as server, ExitStack() as stack:
        host, port = server.stdout.readline().split()[1].split(':')
        sockets = [stack.enter_context(create_connection((host, int(port)), 5)) for _ in range(64)]
        for sock in sockets:
            sock.setsockopt(IPPROTO_TCP, TCP_NODELAY, 1)
        exchange(sockets)
        before = snapshot(server)
        start = monotonic_ns()
        for i in range(REPLIES // batch):
            group = [sockets[j % 64] for j in range(i * batch, (i + 1) * batch)]
            while monotonic_ns() < start + i * gap_us * 1000:
                pass
            exchange(group)
        after = snapshot(server)
        server.stdin.write('quit\n')
        server.stdin.flush()
        assert server.wait(timeout=5) == 0
    return [after[key] - before[key] for key in KEYS]


if __name__ == '__main__':
    print('per', REPLIES, 'replies:', *KEYS)
    for batch, gap in [(1, 200), (1, 50), (5, 1000), (64, 0)]:
        counts = collect(batch, gap)
        assert all(n >= 0 for n in counts) and counts[7] > 0 and counts[8] <= counts[9]
        print(batch, gap, counts, 'per reply:', *(f'{n / REPLIES:.4f}' for n in counts))
