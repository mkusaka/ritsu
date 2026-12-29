"""Print arm64 disassembly with addresses into read-only data relative to its section."""
import re
import struct
import subprocess
from pathlib import Path
import sys


def addresses(program):
    symbols = {}
    for line in subprocess.check_output(['nm', program], text=True).splitlines():
        if match := re.fullmatch(r'([0-9a-f]+) [tT] (.+)', line):
            symbols[int(match[1], 16)] = match[2]
    headers = subprocess.check_output(['objdump', '-h', program], text=True)
    data = []
    for line in headers.splitlines():
        fields = line.split()
        if len(fields) == 5 and fields[1] in ('__const', '__cstring'):
            index, name, size, start, _ = fields
            data.append((index + name, int(start, 16), int(size, 16)))

    image = Path(program).read_bytes()
    # In a thin arm64 executable __TEXT starts at file offset zero. Only
    # recognize Rust panic locations pointing to an actual .rs string.
    base = 0x100000000
    strings = next((start, size) for name, start, size in data if name.endswith('__cstring'))

    def location(address):
        if not 0 <= address - base <= len(image) - 24:
            return None
        ptr, length, line, column = struct.unpack_from('<QQII', image, address - base)
        start, size = strings
        if start <= ptr < ptr + length <= start + size and line and column:
            path = image[ptr - base:ptr - base + length]
            if path.endswith(b'.rs') and path.isascii() and b'\0' not in path:
                return 'location:' + repr(path)
        return None

    def resolve(address):
        if address in symbols:
            return symbols[address]
        for name, start, size in data:
            if start <= address < start + size:
                return location(address) or f'{name}+{address - start}'
        return None
    return resolve


def normalize(lines, resolve):
    pages = {}
    for i, line in enumerate(lines):
        if line.strip() == '...' and i + 2 < len(lines) and lines[i + 2].endswith('>:\n'):
            # objdump's marker for zero alignment padding between functions.
            lines[i] = ''
        op = re.match(r'^[0-9a-f]+:\s+(\w+(?:\.\w+)?)\s+(.*)', line)
        if not op:
            pages.clear()
            continue
        mnemonic, args = op.groups()
        if mnemonic == 'adrp':
            reg, page = args.split()[:2]
            pages[reg.rstrip(',')] = i, int(page, 16)
            continue
        # An ADRP page plus a low twelve-bit offset is one address. Do not
        # mask arithmetic constants, register numbers, or offsets within data.
        ref = re.fullmatch(r'add\s+x\d+, (x\d+), #(0x[\da-f]+)|ldr\s+\w+, \[(x\d+), #(0x[\da-f]+)\]',
                           mnemonic + ' ' + args)
        if ref:
            reg = ref[1] or ref[3]
            imm = ref[2] or ref[4]
            if reg in pages:
                j, page = pages.pop(reg)
                address = page + int(imm, 16)
                if target := resolve(address):
                    lines[j] = lines[j].split(',')[0] + ', PAGE\n'
                    lines[i] = line.replace(imm, target)
        if mnemonic in ('bl', 'blr', 'b', 'br', 'ret'):
            pages.clear()
        elif not mnemonic.startswith(('st', 'cmp', 'tst')):
            for reg in re.findall(r'\b[wx](\d+)\b', args):
                pages.pop('x' + reg, None)
    return lines


if __name__ == '__main__':
    sys.stdout.writelines(normalize(sys.stdin.readlines(), addresses(sys.argv[1])))
