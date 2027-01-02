"""Hosted slow_upload_memory_1000: held Rust heap at equal delivered prefixes."""
import argparse
import base64
from contextlib import ExitStack
import json
import os
import shutil
from pathlib import Path
import socket
import subprocess
import tempfile
import time

from gatecensus import os_counts, settle
from upload_reads import MIB, build, p, validate_control

PREFIX = 96 * 1024
PEERS = 1000


def open_upload(port, protocol, stack):
    sock = stack.enter_context(socket.create_connection(('127.0.0.1', port), timeout=15))
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    if protocol == 'h1':
        sock.sendall(f'POST /1 HTTP/1.1\r\nHost: localhost\r\nContent-Length: {MIB}\r\n\r\n'.encode())
    else:
        sock.sendall(b'GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n'
                     b'Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n'
                     b'Sec-WebSocket-Key: ' + base64.b64encode(os.urandom(16)) + b'\r\n\r\n')
        with sock.makefile('rb') as reply:
            if not reply.readline().startswith(b'HTTP/1.1 101 '):
                raise ValueError('WebSocket handshake failed')
            while (line := reply.readline()) != b'\r\n':
                if not line:
                    raise ValueError('short upgrade')
        sock.sendall(b'\x82\xff' + MIB.to_bytes(8, 'big') + b'\0' * 4)
    return sock


def drained(port, peers):
    until = time.monotonic() + 10
    while time.monotonic() < until:
        out = subprocess.check_output(['ss', '-tnH', 'state', 'established', f'( sport = :{port} )'], text=True)
        rows = [line.split() for line in out.splitlines()]
        if len(rows) == peers and all(row[-4] == '0' for row in rows):
            return
        time.sleep(.025)
    raise ValueError('not every receive queue drained at the held prefix')


def sample(binary, protocol, cpus, record):
    cpu, _, workers = cpus
    with p.process(binary, cpu, 'server', protocol, str(MIB), '64', '-', str(workers), str(PEERS)) as server:
        port = int(server.stdout.readline())
        proc = Path('/proc') / str(server.pid)
        empty = os_counts(proc)['sockets']
        with ExitStack() as stack:
            peers = []
            for count in (PEERS // 2, PEERS):
                new = [open_upload(port, protocol, stack) for _ in range(count - len(peers))]
                for sock in new:
                    sock.sendall(b'x' * PREFIX)
                peers.extend(new)
                # Bring the new half to the same cut before resuming all peers.
                for _ in range(4 if count == PEERS else 0):
                    for sock in new:
                        sock.sendall(b'x')
                    time.sleep(.075)
                for _ in range(4):
                    for sock in peers:
                        sock.sendall(b'x')
                    time.sleep(.075)
                drained(port, count)
                time.sleep(.25)
                hold = settle(server, accepted=count, ready=count, closed=0, replies=0, errors=0)
                held = os_counts(proc)
                if held['sockets'] != empty + count:
                    raise ValueError(f'expected {count} additional sockets: {held}')
                # 96 KiB + 4 vs + 8 stays in the same known body/frame and size class.
                record(dict(peers=count, delivered=PREFIX + (4 if count < PEERS else 8), **hold, **held))
            server.terminate()
            server.wait(timeout=10)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('base')
    cli.add_argument('candidate')
    cli.add_argument('out', type=Path)
    args = cli.parse_args()
    if os.getenv('GITHUB_ACTIONS') != 'true':
        cli.error('run the 1,000-connection test only on hosted Linux')
    for revision in (args.base, args.candidate):
        validate_control(revision)
    cpus = p.placement(False)
    subprocess.run(['git', 'merge-base', '--is-ancestor', args.base, args.candidate], check=True)
    target = p.ROOT / 'target/slow-upload'
    target.mkdir(parents=True, exist_ok=True)
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as tmp, (args.out / 'slow.jsonl').open('w') as raw:
        folder = Path(tmp)
        candidate = folder / 'trial'
        candidate.mkdir()
        p.archive(p.ROOT, args.candidate, candidate)
        shutil.rmtree(candidate / 'perf/receive')
        shutil.copytree(p.ROOT / 'perf/receive', candidate / 'perf/receive', ignore=shutil.ignore_patterns('target'))
        bins = build(args.base, target, folder, instrument=True, candidate_root=candidate)
        failed = []
        for protocol in ('h1', 'ws'):
            slopes = {}
            for arm in ('present', 'repeat', 'candidate', 'tokio'):
                rows = []

                def record(row):
                    rows.append(row)
                    print(json.dumps(dict(protocol=protocol, arm=arm, **row)), file=raw, flush=True)

                sample(bins[arm], protocol, cpus, record)
                slopes[arm] = (rows[1]['heap_bytes'] - rows[0]['heap_bytes']) / (PEERS // 2)
            print(protocol, 'live heap bytes per added slow peer:', slopes, flush=True)
            if slopes['candidate'] > slopes['present']:
                failed.append(protocol)
        if failed:
            raise SystemExit('slow_upload_memory_1000 exceeded main: ' + ', '.join(failed))


if __name__ == '__main__':
    main()
