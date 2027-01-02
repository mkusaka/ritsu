"""Short Linux loopback probes. Timings are not product comparisons."""
import asyncio
import collections
import json
import os
from pathlib import Path
import signal
import sys
import time

ROOT = Path(__file__).resolve().parent


def ticks(pid):
    readings = {}
    for p in Path(f'/proc/{pid}/task').glob('*/stat'):
        try:
            fields = p.read_text().rsplit(')', 1)[1].split()
            readings[p.parent.name] = int(fields[11]) + int(fields[12])
        except (FileNotFoundError, ProcessLookupError):
            pass
    return readings


async def probe(tool, plant, client, server, out):
    arrivals = []
    start = time.monotonic()
    stall = None
    event_at = 12 if tool == 'wrk2' else 2.5

    async def respond(reader, writer):
        nonlocal stall
        try:
            while True:
                await reader.readuntil(b'\r\n\r\n')
                now = time.monotonic()
                arrivals.append(now)
                # Once the stream is in flight, stall every request in the same window.
                if plant == 'stall' and now - start >= event_at:
                    if stall is None:
                        stall = now
                    if now - stall < .1:
                        await asyncio.sleep(stall + .1 - now)
                writer.write(b'HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok')
                await writer.drain()
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        finally:
            writer.close()

    os.sched_setaffinity(0, {server})
    async with await asyncio.start_server(respond, '127.0.0.1', 0) as listener:
        url = f'http://127.0.0.1:{listener.sockets[0].getsockname()[1]}/'
        rate = 50_000 if plant == 'demand' else 200
        burn = plant == 'client-cpu'
        commands = {
            'oha': ['oha', '-z', '6s', '-c', '16', '-q', str(rate), '--latency-correction', '--no-tui', '--output-format', 'json', url],
            'wrk2': ['wrk2', '-d16s', '-c16', '-t1', '-R', str(rate), '--latency',
                     *(['-s', str(ROOT / 'wrk-burn.lua')] if burn else []), url],
            'k6': ['k6', 'run', '--quiet', str(ROOT / 'k6.js')],
        }
        start = time.monotonic()
        env = dict(os.environ, PROBE_URL=url, PROBE_RATE=str(rate), PROBE_BURN='1' if burn else '0')
        proc = await asyncio.create_subprocess_exec('taskset', '-c', str(client), *commands[tool],
            env=env, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT)
        peak = collections.defaultdict(int)
        communicate = asyncio.create_task(proc.communicate())
        suspended = False
        try:
            while not communicate.done():
                elapsed = time.monotonic() - start
                for tid, total in ticks(proc.pid).items():
                    peak[tid] = max(peak[tid], total)
                if plant == 'late-client' and elapsed > event_at and not suspended:
                    try:
                        proc.send_signal(signal.SIGSTOP)
                        try:
                            await asyncio.sleep(.15)
                        finally:
                            proc.send_signal(signal.SIGCONT)
                    except ProcessLookupError:
                        pass
                    suspended = True
                if elapsed > 25:
                    proc.kill()
                    break
                await asyncio.sleep(.02)
            data, _ = await communicate
        finally:
            if proc.returncode is None:
                proc.kill()
                await proc.wait()
    duration = time.monotonic() - start
    busy = max(peak.values(), default=0) / (os.sysconf('SC_CLK_TCK') * duration)
    label = f'{tool}-{plant}'
    (out / f'{label}.txt').write_bytes(data)
    (out / f'{label}-arrivals.json').write_text(json.dumps([round(t - start, 6) for t in arrivals]))
    gap = max((b - a for a, b in zip(arrivals, arrivals[1:])), default=0)
    print(f'{label} exit={proc.returncode} requests_seen_by_server={len(arrivals)} '
          f'longest_arrival_gap_ms={gap*1000:.1f} busiest_thread={busy:.3f} wall_s={duration:.2f}', flush=True)


async def main(out):
    out.mkdir(parents=True, exist_ok=True)
    cpus = sorted(os.sched_getaffinity(0))
    if len(cpus) < 2:
        raise RuntimeError('need disjoint client and server CPUs')
    for tool in ('oha', 'wrk2', 'k6'):
        for plant in ('quiet', 'stall', 'late-client', 'demand', 'client-cpu'):
            if plant == 'client-cpu' and tool == 'oha':
                continue  # No client-side script hook; the demand probe is not equivalent.
            await probe(tool, plant, cpus[0], cpus[1], out)


if __name__ == '__main__':
    asyncio.run(main(Path(sys.argv[1])))
