#!/usr/bin/env python3
"""Attribute plain serve's retained book instructions to their linked source lines."""
import argparse
from collections import Counter
import os
from pathlib import Path
import re
import runpy
import signal
import socket
import subprocess
import time

from http1_screen import announcement, fixture, read_reply

MAP = runpy.run_path(str(Path(__file__).with_name('costgate.py')))['MAP']
BOOK = re.compile(r'(?:/|^)(handlers\.rs):(\d+)(?:\s|$)')
OUTLINED = re.compile(r'<__aarch64_(?:cas|swp|ldadd|ldclr|ldeor|ldset)')


def capture(binary, n, raw):
    request, body = fixture('get1')
    command = ['valgrind', '-q', '--tool=callgrind', '--dump-instr=yes',
               f'--callgrind-out-file={raw}', binary, 'serve']
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True, start_new_session=True) as server:
        try:
            tag, _, port = announcement(server).split(',')
            if tag != 'listen':
                raise ValueError('missing listener announcement')
            with socket.create_connection(('127.0.0.1', int(port)), timeout=15) as sock, sock.makefile('rb') as reader:
                sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                for _ in range(n // 32):
                    sock.sendall(request * 32)
                    for _ in range(32):
                        read_reply(reader, body, b'content-length: 0\r\n')
                sock.shutdown(socket.SHUT_WR)
                if reader.read(1):
                    raise ValueError('unexpected reply after the train')
            subprocess.run(['callgrind_control', '-d', str(server.pid)], check=True, timeout=15)
            dump = raw.with_suffix('.callgrind.1')
            deadline = time.monotonic() + 15
            while not dump.is_file() or b'\ntotals:' not in dump.read_bytes():
                if time.monotonic() >= deadline:
                    raise TimeoutError(f'no complete Callgrind dump: {dump}')
                time.sleep(.05)
            return dump
        finally:
            if server.poll() is None:
                os.killpg(server.pid, signal.SIGKILL)


def line_counts(binary, code, dump):
    instructions = {pc: insn for _, body in code.values() for pc, insn in body.items()}
    with dump.open() as stream:
        own, _, rmw, fences = MAP['callgrind'](stream, code, by_instruction=True)
    addresses = sorted(pc for pc, count in own.items() if isinstance(pc, int) and count)
    source = subprocess.check_output(['addr2line', '-a', '-i', '-e', binary], text=True,
                                     input=''.join(f'{pc:x}\n' for pc in addresses))
    totals = [Counter() for _ in range(4)]
    used = set()
    for line in source.splitlines():
        if line.startswith('0x'):
            pc = int(line, 16)
        elif pc not in used and (at := BOOK.search(line)):
            used.add(pc)
            key = int(at[2])
            for table, count in zip(totals, (own[pc], rmw[pc], fences[pc],
                                           own[pc] if OUTLINED.search(instructions[pc].args) else 0), strict=True):
                table[key] += count
    if not used:
        raise ValueError('no instructions attributed to handlers.rs')
    return totals


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path, help='non-PIE debug release build named cost-work')
    parser.add_argument('out', type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    asm = subprocess.check_output(['objdump', '-dw', '--no-show-raw-insn', '--demangle=rust', binary], text=True)
    code = MAP['disassemble'](asm.splitlines())
    counts = [line_counts(binary, code, capture(binary, n, args.out / f'{n}.callgrind')) for n in (128, 384)]
    print('| Line | Self Ir/reply | In-line RMW/reply | Fences/reply | Outlined RMW calls/reply |')
    print('| --- | ---: | ---: | ---: | ---: |')
    for line in sorted(counts[0][0].keys() | counts[1][0].keys()):
        delta = [(hi[line] - lo[line]) / 256 for lo, hi in zip(*counts, strict=True)]
        if any(delta):
            print(f'| handlers.rs:{line} | ' + ' | '.join(f'{v:.3f}' for v in delta) + ' |')


if __name__ == '__main__':
    main()
