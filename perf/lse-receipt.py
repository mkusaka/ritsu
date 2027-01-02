#!/usr/bin/env python3
"""Read the dispatch bytes of a stopped Linux ARM64 benchmark, after constructors."""
import re
import sys


def flag_address(instructions):
    for page, load, branch in zip(instructions, instructions[1:], instructions[2:]):
        base = re.search(r'\badrp\s+x(\d+),\s*(0x[\da-f]+|[\da-f]+)', page)
        byte = re.search(r'\bldrb\s+w(\d+),\s*\[x(\d+)(?:,\s*#(0x[\da-f]+|\d+))?\]', load)
        test = re.search(r'\bcbn?z\s+w(\d+),', branch)
        if base and byte and test and base[1] == byte[2] and byte[1] == test[1]:
            return int(base[2], 16) + int(byte[3] or '0', 0)
    raise ValueError('unrecognized outlined-atomic dispatch')


def observe(gdb):
    frame = gdb.selected_frame()
    inferior = gdb.selected_inferior()
    state = set()
    for helper in ('__aarch64_ldadd8_relax', '__aarch64_cas4_acq', '__aarch64_swp4_rel'):
        try:
            address = int(gdb.parse_and_eval('(void *)&' + helper))
        except gdb.error as error:
            if 'No symbol' not in str(error):
                raise
            continue
        ops = frame.architecture().disassemble(address, count=12)
        flag = flag_address([x['asm'] for x in ops])
        state.add('on' if bytes(inferior.read_memory(flag, 1))[0] else 'off')
    if len(state) > 1:
        raise ValueError('outlined helpers disagree about LSE')
    print('lse-receipt', next(iter(state), 'no-probed-helpers'))


def receipt(binary, *args, env=None):
    from pathlib import Path
    import subprocess

    result = subprocess.run(['gdb', '-nx', '-q', '-batch', '-ex', 'set disable-randomization off',
                             '-ex', 'set debuginfod enabled off', '-ex', 'start',
                             '-x', str(Path(__file__).resolve()), '--args', binary, *args],
                            text=True, capture_output=True, timeout=30, check=True, env=env)
    states = [s.split()[1] for s in result.stdout.splitlines() if s.startswith('lse-receipt ')]
    if len(states) != 1:
        raise ValueError(f'missing running-process LSE receipt: {result.stderr}')
    return states[0]


def require_match(states):
    if set(states) not in ({'on'}, {'off'}):
        raise ValueError(f'incomparable ARM64 outlined-atomic modes: {states}')


if 'gdb' in sys.modules:
    observe(sys.modules['gdb'])
elif __name__ == '__main__':
    import platform

    if platform.machine() == 'aarch64':
        states = [receipt(binary) for binary in sys.argv[1:]]
        for binary, state in zip(sys.argv[1:], states, strict=True):
            print(binary, state, sep='\t')
        require_match(states)
