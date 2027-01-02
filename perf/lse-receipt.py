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
COMPARE_RUST = '1.100.0'


def executed_mode(read, step, register, marker, lse):
    """Follow PCs, not symbol lookup; validate the test byte against the chosen path."""
    dispatch = None
    exclusive = ('ldxr', 'ldaxr')
    for _ in range(64):
        owner, pc, instructions = read()
        op, following = instructions[:2]
        opcode = op.split()[0]
        if owner == marker:
            if opcode.startswith(lse):
                return 'inline-lse'
            if opcode in exclusive:
                return 'inline-llsc'
        elif dispatch is not None:
            flag, fast_pc, slow_pc = dispatch
            if (pc == fast_pc and opcode.startswith(lse)) or (pc == slow_pc and opcode in exclusive):
                fast = pc == fast_pc
                return ('on' if fast else 'off') if flag == fast else 'unknown'
        else:
            load = re.match(r'ldrb\s+w(\d+),', op)
            branch = re.match(r'cbn?z\s+w(\d+),', following)
            if load and branch and load[1] == branch[1]:
                # Match both outcomes in this small helper, even if GDB gives
                # the reached implementation an alias rather than its ABI name.
                fast = [pc + 4*i for i, text in enumerate(instructions) if text.split()[0].startswith(lse)]
                slow = [pc + 4*i for i, text in enumerate(instructions) if text.split()[0] in exclusive]
                if len(fast) == len(slow) == 1:
                    step()
                    dispatch = bool(register(load[1]) & 0xff), fast[0], slow[0]
                    continue
        step()
    return 'unknown'


def observe(gdb):
    def step():
        gdb.execute('stepi', to_string=True)

    def read():
        frame = gdb.selected_frame()
        pc = frame.pc()
        ops = frame.architecture().disassemble(pc, count=10)
        return frame.name(), pc, tuple(row['asm'].lower().strip() for row in ops)

    states = []
    exits = []
    gdb.events.exited.connect(lambda event: exits.append(getattr(event, 'exit_code', None)))
    try:
        # Resolve the executable's unique probes at main. Looking up the next
        # name inside Rust's helper would use that frame's language and scope.
        gdb.execute('set language c', to_string=True)
        addresses = [int(gdb.parse_and_eval('(void *)&' + marker)) for marker, _, _ in PROBES]
        for (marker, helper, lse), address in zip(PROBES, addresses, strict=True):
            gdb.Breakpoint(f'*{address:#x}', temporary=True, internal=True)
            gdb.execute('continue', to_string=True)
            if gdb.selected_frame().pc() != address:
                break
            state = executed_mode(read, step, lambda n: int(gdb.parse_and_eval('$x' + n)), marker, lse)
            print(f'LSE trace {helper}: {state}', file=sys.stderr)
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
