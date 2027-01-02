#!/usr/bin/env python3
"""Trace three real atomic call sites in the Linux ARM64 measurement binary."""
import re
import sys

PROBES = (
    ('ritsu_lse_add', '__aarch64_ldadd8_relax', ('ldadd', 'stadd')),
    ('ritsu_lse_cas', '__aarch64_cas4_acq', ('cas',)),
    ('ritsu_lse_swap', '__aarch64_swp4_rel', ('swp',)),
)
MODES = {'on', 'off', 'inline-lse', 'inline-llsc'}


def executed_mode(read, step, register, marker, helper, lse):
    """Follow PCs, not symbol lookup; validate the test byte against the chosen path."""
    flag = None
    for _ in range(64):
        owner, (op, following) = read()
        if owner == helper:
            load = re.match(r'ldrb\s+w(\d+),', op)
            branch = re.match(r'cbn?z\s+w(\d+),', following)
            if load and branch and load[1] == branch[1]:
                step()
                flag = bool(register(load[1]) & 0xff)
                continue
        if owner in (marker, helper):
            opcode = op.split()[0]
            if opcode.startswith(lse):
                fast = True
            elif opcode in ('ldxr', 'ldaxr'):
                fast = False
            else:
                step()
                continue
            if owner == marker:
                return 'inline-lse' if fast else 'inline-llsc'
            return ('on' if fast else 'off') if flag == fast else 'unknown'
        step()
    return 'unknown'


def observe(gdb):
    def step():
        gdb.execute('stepi', to_string=True)

    def read():
        frame = gdb.selected_frame()
        ops = frame.architecture().disassemble(frame.pc(), count=2)
        return frame.name(), tuple(row['asm'].lower().strip() for row in ops)

    states = []
    exits = []
    gdb.events.exited.connect(lambda event: exits.append(getattr(event, 'exit_code', None)))
    try:
        for marker, helper, lse in PROBES:
            gdb.Breakpoint('*' + marker, temporary=True, internal=True)
            gdb.execute('continue', to_string=True)
            if gdb.selected_frame().name() != marker:
                break
            state = executed_mode(read, step, lambda n: int(gdb.parse_and_eval('$x' + n)),
                                  marker, helper, lse)
            states.append(state)
        if len(states) == len(PROBES) and len(set(states)) == 1 and states[0] in MODES:
            gdb.execute('continue', to_string=True)
            if exits == [0]:
                print('lse-receipt', states[0])
                return
    except (gdb.error, ValueError, IndexError) as error:
        print(f'LSE trace: {error}', file=sys.stderr)
    print('lse-receipt unknown')


def receipt(binary, *, env=None):
    from pathlib import Path
    import subprocess

    try:
        result = subprocess.run(['gdb', '-nx', '-q', '-batch', '-ex', 'set disable-randomization off',
                                 '-ex', 'set debuginfod enabled off', '-ex', 'start',
                                 '-x', str(Path(__file__).resolve()), '--args', binary, '--lse-receipt'],
                                text=True, capture_output=True, timeout=30, check=True, env=env)
    except (OSError, subprocess.SubprocessError) as error:
        print(f'LSE receipt unavailable: {error}', file=sys.stderr)
        return 'unknown'
    states = [s.removeprefix('lse-receipt ').strip() for s in result.stdout.splitlines()
              if s.startswith('lse-receipt ')]
    if len(states) == 1 and states[0] in MODES:
        return states[0]
    if result.stderr:
        print(result.stderr, file=sys.stderr)
    return 'unknown'


def require_match(states):
    if len(set(states)) != 1 or states[0] not in MODES:
        raise ValueError(f'incomparable ARM64 atomic modes: {states}')


if 'gdb' in sys.modules:
    observe(sys.modules['gdb'])
elif __name__ == '__main__':
    import platform

    if platform.machine() == 'aarch64':
        states = [receipt(binary) for binary in sys.argv[1:]]
        for binary, state in zip(sys.argv[1:], states, strict=True):
            print(binary, state, sep='\t')
        require_match(states)
