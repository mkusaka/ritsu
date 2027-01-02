#!/usr/bin/env python3
"""Attribute the spawn screen's N/2N instruction deltas to linked functions."""
from collections import Counter
import gzip
from pathlib import Path
import runpy
import subprocess
import sys


if __name__ == '__main__':
    work, out = map(Path, sys.argv[1:])
    tools = runpy.run_path(str(Path(__file__).with_name('cost-map.py')))
    print('arm\tcore\tround\tn\tfunction\tself-Ir\tRMW\tfences')
    for binary in sorted(work.glob('*/cost-work')):
        arm = binary.parent.name
        asm = subprocess.check_output(
            ['objdump', '-dw', '--no-show-raw-insn', '--demangle=rust', binary], text=True)
        with gzip.open(out / f'{arm}.asm.gz', 'wt') as dest:
            dest.write(asm)
        code = tools['disassemble'](asm.splitlines())
        for trace in sorted(binary.parent.glob('*.cg')):
            core, round_, n = trace.stem.split('.')
            with trace.open() as lines:
                ir, _, rmw, fences = tools['callgrind'](lines, code)
            totals = [Counter() for _ in range(3)]
            for key in ir:
                name = code[key][0] if isinstance(key, int) else key
                name = tools['HASH'].sub('', name)
                for counts, dest in zip((ir, rmw, fences), totals, strict=True):
                    dest[name] += counts[key]
            for name in sorted(totals[0]):
                print(arm, core, round_, n, name, *(counts[name] for counts in totals), sep='\t')
