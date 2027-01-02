#!/usr/bin/env python3
"""On-demand static cost screen for linked release artifacts and Rust source hints."""
import argparse
from bisect import bisect_right
from collections import defaultdict, deque
from functools import cache
from io import BytesIO
from pathlib import Path
import re
import subprocess

import capstone as cs
from capstone import arm64, x86
from elftools.dwarf.descriptions import describe_form_class
from elftools.dwarf.dwarfinfo import DebugSectionDescriptor, DWARFInfo, DwarfConfig
from elftools.common.exceptions import ELFError
from elftools.dwarf.structs import DWARFStructs
from elftools.elf.elffile import ELFFile

FORBID = {
    'alloc': re.compile(r'(^|::|_)_*(rust_(alloc|alloc_zeroed|realloc)|__rdl_(alloc|alloc_zeroed|realloc))\b|^(malloc|calloc|realloc|aligned_alloc)$'),
    'panic': re.compile(r'^(core::panicking::|std::panicking::begin_panic|rust_begin_unwind)|\bpanic_(fmt|bounds_check|noreturn|misaligned_pointer_dereference)\b'),
    'lock': re.compile(r'^(pthread_(mutex|rwlock)_(try|timed)?(rd|wr)?lock|mtx_(try|timed)?lock)$'
                       r'|(?:^|::)(?:Mutex|RwLock)(?:<.*>)?>?::(?:try_lock|lock|lock_contended|read|write|try_read|try_write|read_contended|write_contended)$'
                       r'|^_RNv.*_3std.*(?:5Mutex|6RwLock).*(?:4lock|8try_lock|4read|5write)(?:$|[A-Z])'),
    'outline': re.compile(r'^__aarch64_(?:cas|swp|ld(?:add|clr|eor|set))'),
}


def policy(line):
    pattern, *rules = map(str.strip, line.split(';'))
    if not pattern or not rules:
        raise ValueError('expected SYMBOL_REGEX; RULE[; RULE ...]')
    for rule in rules:
        if rule not in FORBID and not re.fullmatch(r'(rmw|stack)<=\d+', rule):
            raise ValueError(f'unsupported rule: {rule}')
    return re.compile(pattern), rules


def spans(dwarf, die):
    attrs = die.attributes
    if 'DW_AT_ranges' in attrs:
        cu = die.cu.get_top_DIE()
        base = cu.attributes.get('DW_AT_low_pc')
        base = base.value if base else 0
        for item in dwarf.range_lists().get_range_list_at_offset(attrs['DW_AT_ranges'].value, die.cu):
            if hasattr(item, 'base_address'):
                base = item.base_address
            else:
                offset = 0 if item.is_absolute else base
                yield item.begin_offset + offset, item.end_offset + offset
    elif 'DW_AT_low_pc' in attrs and 'DW_AT_high_pc' in attrs:
        start = attrs['DW_AT_low_pc'].value
        high = attrs['DW_AT_high_pc']
        end = high.value if describe_form_class(high.form) == 'address' else start + high.value
        yield start, end


def name_of(die):
    attrs = die.attributes
    if 'DW_AT_abstract_origin' in attrs:
        return name_of(die.get_DIE_from_attribute('DW_AT_abstract_origin'))
    if 'DW_AT_specification' in attrs:
        return name_of(die.get_DIE_from_attribute('DW_AT_specification'))
    names = [attrs[k].value.decode(errors='replace') for k in ('DW_AT_name', 'DW_AT_linkage_name') if k in attrs]
    prefix = []
    node = die.get_parent()
    while node and node.tag in ('DW_TAG_namespace', 'DW_TAG_structure_type'):
        if 'DW_AT_name' in node.attributes:
            prefix.append(node.attributes['DW_AT_name'].value.decode(errors='replace'))
        node = node.get_parent()
    if prefix and names:
        names.insert(0, '::'.join([*reversed(prefix), names[0]]))
    return names


def macho(path):
    import lief  # Only needed on the Mach-O path.

    def open_one(file):
        binary = lief.MachO.parse(str(file))
        if binary is None or len(binary) != 1:
            raise ValueError('expected a thin Mach-O; select one slice first')
        return binary.at(0)

    binary = open_one(path)
    cpu = binary.header.cpu_type.name
    if cpu not in ('ARM64', 'X86_64') or not binary.has_function_starts:
        raise ValueError('missing Mach-O function-start table or unsupported architecture')
    text = binary.get_section('__TEXT', '__text')
    if text is None:
        raise ValueError('missing Mach-O text')
    base, code = text.virtual_address, bytes(text.content)
    dsym = Path(f'{path}.dSYM/Contents/Resources/DWARF') / Path(path).name
    debug = open_one(dsym) if dsym.is_file() else binary
    if bytes(debug.uuid.uuid) != bytes(binary.uuid.uuid):
        raise ValueError('dSYM UUID does not match the executable')
    if debug.get_section('__DWARF', '__debug_info') is None:
        raise ValueError('missing Mach-O DWARF; use the matching dSYM')
    sections = {f'{s.name.lstrip("_")}_sec': s for s in debug.sections if s.segment_name == '__DWARF'}
    fieldnames = ('info aranges abbrev frame str loc ranges line pubtypes pubnames addr '
                  'str_offsets line_str loclists rnglists sup types').split()
    fields = {f'debug_{name}_sec': None for name in fieldnames}
    for key in fields.keys() & sections.keys():
        s = sections[key]
        fields[key] = DebugSectionDescriptor(BytesIO(bytes(s.content)), s.name, 0, s.size, s.virtual_address)
    dwarf = DWARFInfo(DwarfConfig(True, 'x64' if cpu == 'X86_64' else 'AArch64', 8),
                     **fields, eh_frame_sec=None, gnu_debugaltlink_sec=None)
    starts = sorted(a for offset in binary.function_starts.functions
                    if base <= (a := binary.imagebase + offset) < base + len(code))
    bodies = {a: (0, b - a) for a, b in zip(starts, [*starts[1:], base + len(code)])}
    imports = {}
    if stubs := binary.get_section('__TEXT', '__stubs'):
        symbols = list(binary.dynamic_symbol_command.indirect_symbols)
        if stubs.reserved2:
            for i in range(stubs.size // stubs.reserved2):
                idx = stubs.reserved1 + i
                if idx < len(symbols):
                    imports[stubs.virtual_address + i * stubs.reserved2] = symbols[idx].name.removeprefix('_')
    return cpu == 'X86_64', {0: (base, code)}, bodies, dwarf, imports


class Artifact:
    def __init__(self, path):
        self.names = defaultdict(set)
        self.inline = defaultdict(list)
        self.ambiguous = set()
        self.frames = {}
        self.imports = {}
        self.got = {}
        with open(path, 'rb') as stream:
            is_elf = stream.read(4) == b'\x7fELF'
            if is_elf:
                self.load_elf(ELFFile(stream), path)
            else:
                self.x86, self.sections, self.bodies, dwarf, self.imports = macho(path)
                self.starts = sorted(self.bodies)
                self.load_names(path, macho=True)
                self.load_inline(dwarf)
        self.dis = cs.Cs(cs.CS_ARCH_X86, cs.CS_MODE_64) if self.x86 else cs.Cs(cs.CS_ARCH_ARM64, cs.CS_MODE_LITTLE_ENDIAN)
        self.dis.detail = True

    def load_elf(self, elf, path):
        machine = elf['e_machine']
        if (elf['e_type'] not in ('ET_EXEC', 'ET_DYN') or elf.elfclass != 64
                or not elf.little_endian or machine not in ('EM_X86_64', 'EM_AARCH64')):
            raise ValueError('expected x86-64 or AArch64 little-endian linked ELF')
        self.x86 = machine == 'EM_X86_64'
        self.sections = {i: (s['sh_addr'], s.data()) for i, s in enumerate(elf.iter_sections()) if s['sh_flags'] & 4}
        symtab = elf.get_section_by_name('.symtab')
        if not symtab or not elf.has_dwarf_info(strict=True):
            raise ValueError('missing .symtab or DWARF')
        self.bodies = {}
        for sym in symtab.iter_symbols():
            a, n, sec = sym['st_value'], sym['st_size'], sym['st_shndx']
            if sym['st_info']['type'] != 'STT_FUNC' or sec not in self.sections:
                continue
            self.names[a].add(sym.name)
            if n:
                if a in self.bodies and self.bodies[a] != (sec, n):
                    self.ambiguous.add(a)
                self.bodies[a] = (sec, n)
        self.starts = sorted(self.bodies)
        relro = [(s['p_vaddr'], s['p_vaddr'] + s['p_memsz']) for s in elf.iter_segments()
                 if s['p_type'] == 'PT_GNU_RELRO']
        if self.x86 and (rela := elf.get_section_by_name('.rela.dyn')):
            for r in rela.iter_relocations():
                slot, target = r['r_offset'], r['r_addend']
                # R_X86_64_RELATIVE has no symbol resolver. The loader seals RELRO after relocation.
                if r['r_info_type'] == 8 and target in self.bodies and any(lo <= slot <= hi - 8 for lo, hi in relro):
                    self.got[slot] = target
        self.load_names(path)
        self.load_inline(elf.get_dwarf_info())
        if section := elf.get_section_by_name('.stack_sizes'):
            fmt = DWARFStructs(little_endian=True, dwarf_format=32, address_size=8)
            data = BytesIO(section.data())
            while data.tell() < section.data_size:
                a = fmt.the_Dwarf_target_addr.parse_stream(data)
                size = fmt.the_Dwarf_uleb128.parse_stream(data)
                self.frames[a] = max(size, self.frames.get(a, 0))

    def load_names(self, path, macho=False):
        for line in subprocess.check_output(['llvm-nm', '-nC', '--defined-only', path], text=True).splitlines():
            if m := re.fullmatch(r'([0-9a-fA-F]+) [tTwWiI] (.+)', line):
                a = int(m[1], 16)
                if a in self.names or macho and a in self.bodies:
                    name = m[2].removeprefix('_') if macho else m[2]
                    self.names[a].update((name, re.sub(r'::h[0-9a-f]{16}$', '', name)))

    def load_inline(self, dwarf):
        for cu in dwarf.iter_CUs():
            for die in cu.iter_DIEs():
                if die.tag != 'DW_TAG_inlined_subroutine':
                    continue
                ranges = [(lo, hi) for lo, hi in spans(dwarf, die) if 0 < lo < hi]
                if not ranges:
                    continue
                names = name_of(die)
                for lo, hi in ranges:
                    owner = self.owner(lo, hi)
                    self.inline[owner].append((lo, hi, names))

    def owner(self, lo, hi):
        i = bisect_right(self.starts, lo) - 1
        if i >= 0:
            a = self.starts[i]
            if hi <= a + self.bodies[a][1] and a not in self.ambiguous:
                return a
        return None

    @cache
    def inspect(self, a, ranges=()):
        hits, edges, unknown, rmws = {}, {}, set(), set()
        names = self.names.get(a) or {self.imports.get(a, f'{a:#x}')}
        label = min(names, key=lambda s: (s.startswith(('_Z', '_R')), len(s), s))
        if a not in self.bodies or a in self.ambiguous:
            for category, rule in FORBID.items():
                if a in self.imports and rule.search(label):
                    hits[category] = (a, label)
            return hits, edges, {f'no unique body for {label}'}, rmws
        sec, n = self.bodies[a]
        base, data = self.sections[sec]
        end = a + n
        owners = [] if ranges else [(a, end, self.names[a])]
        for lo, hi, names in [*owners, *self.inline[a]]:
            if ranges and not any(lo < stop and start < hi for start, stop in ranges):
                continue
            for category, rule in FORBID.items():
                matches = sorted(name for name in names if rule.search(name))
                if matches:
                    hits.setdefault(category, (lo, matches[0]))
        pc = a
        decoded, branches = set(), set()
        for ins in self.dis.disasm(data[a - base:end - base], a):
            decoded.add(ins.address)
            pc = ins.address + ins.size
            if ranges and not any(lo <= ins.address < hi for lo, hi in ranges):
                continue
            op = ins.mnemonic
            if self.x86:
                locked = 0xf0 in ins.prefix
                exchange = op == 'xchg' and any(v.type == x86.X86_OP_MEM for v in ins.operands)
                transfer = ins.group(cs.CS_GRP_JUMP) or ins.group(cs.CS_GRP_CALL)
                imm = x86.X86_OP_IMM
            else:
                locked = re.fullmatch(r'(?:cas|swp|ld(?:add|clr|eor|set|smax|smin|umax|umin)|st(?:add|clr|eor|set|smax|smin|umax|umin))[a-z0-9]*|stl?x[pr][bh]?', op)
                exchange = False
                transfer = (ins.group(cs.CS_GRP_JUMP) or ins.group(cs.CS_GRP_CALL)
                            or op.startswith(('cb', 'tb', 'bl', 'br')) and op != 'brk')
                imm = arm64.ARM64_OP_IMM
            if locked or exchange:
                rmws.add(ins.address)
            if op in ('syscall', 'sysenter', 'int', 'svc', 'hvc', 'smc', 'ud2', 'brk'):
                unknown.add(f'{label}+{ins.address - a:#x}: {op}')
            if not transfer:
                continue
            operand = ins.operands[-1] if ins.operands else None
            if operand is not None and operand.type == imm:
                target = operand.imm
            elif (self.x86 and operand is not None and operand.type == x86.X86_OP_MEM
                  and operand.mem.base == x86.X86_REG_RIP and operand.mem.index == 0
                  and operand.mem.segment == 0 and pc + operand.mem.disp in self.got):
                target = self.got[pc + operand.mem.disp]
            else:
                unknown.add(f'{label}+{ins.address - a:#x}: indirect {op}')
                continue
            if not a <= target < end or ins.group(cs.CS_GRP_CALL):
                edges.setdefault(target, ins.address)
            else:
                branches.add(target)
        if branches - decoded:
            unknown.add(f'{label}: branch to an undecoded address')
        if pc != end:
            unknown.add(f'{label}: undecoded bytes at {pc:#x}')
        return hits, edges, unknown, rmws

    def match(self, pattern):
        def matches(names):
            return any(pattern.search(name) for name in names)
        found = {a: () for a, names in self.names.items() if matches(names)}
        for a, frames in self.inline.items():
            if a not in found:
                if ranges := tuple((lo, hi) for lo, hi, names in frames if matches(names)):
                    found[a] = ranges
        return found

    def score(self, root, rules, ranges):
        pending = deque([(root, ranges)])
        visited, unknown, rmws = set(), set(), set()
        if ranges:
            unknown.add('inline DWARF is attribution, not a complete function body')
        hits = {}
        parents = {root: None}
        while pending:
            a, scope = pending.popleft()
            if (a, scope) in visited:
                continue
            visited.add((a, scope))
            local, edges, gaps, sites = self.inspect(a, scope)
            for edge, site in sorted(edges.items()):
                if edge not in parents or edge == root and ranges and (edge, ()) not in visited:
                    if edge != root:
                        parents[edge] = (a, site)
                    pending.append((edge, ()))
            for category, witness in local.items():
                hits.setdefault(category, (a, *witness))
            unknown.update(gaps)
            rmws.update(sites)

        # shortcut: use LLVM's per-body stack-size records only; ordinary builds omit them.
        # Charge red zone and return slot on x86 even when unused. Tail edges are overcharged.
        visiting = set()

        @cache
        def stack(a):
            if a in visiting or a not in self.frames:
                return None
            visiting.add(a)
            children = [stack(b) for b in self.inspect(a)[1]]
            visiting.remove(a)
            if None in children:
                return None
            return self.frames[a] + (136 if self.x86 else 0) + max(children, default=0)

        for rule in rules:
            if rule in hits:
                body, site, name = hits[rule]
                chain = [site]
                while parents[body] is not None:
                    body, caller = parents[body]
                    chain.append(caller)
                yield 'FAIL', rule, f'{name} at {" -> ".join(f"{pc:#x}" for pc in reversed(chain))}'
                continue
            kind, _, limit = rule.partition('<=')
            value = None
            if kind == 'rmw':
                value = len(rmws)
            elif kind == 'stack' and not unknown:
                value = stack(root)
            if value is not None and value > int(limit):
                # Stack is a conservative bound; exceeding it is a budget refusal, not a measured overflow.
                unit = 'static sites' if kind == 'rmw' else 'bytes (conservative bound)'
                yield 'FAIL', rule, f'{value} {unit}'
            elif unknown:
                yield 'UNKNOWN', rule, f'{sorted(unknown)[0]} ({len(unknown)} gaps)'
            elif kind == 'stack' and value is None:
                yield 'UNKNOWN', rule, 'no complete static stack-size records or recursive call graph'
            else:
                yield 'PASS', rule, '' if value is None else str(value)


def nodes(root):
    todo = [root] if root is not None else []
    while todo:
        node = todo.pop()
        yield node
        todo.extend(reversed(node.named_children))


def source_hints(data, parser):
    root = parser.parse(data).root_node
    for node in nodes(root):
        if node.type == 'unsafe_block':
            for call in nodes(node):
                if call.type != 'call_expression':
                    continue
                function = call.child_by_field_name('function')
                args = call.child_by_field_name('arguments')
                field = function.child_by_field_name('field') if function is not None else None
                if field is None or args is None:
                    continue
                if field.text in (b'get_unchecked', b'get_unchecked_mut') and len(args.named_children) == 1:
                    yield call.start_point.row + 1, 'unsafe', 'try a checked lookup; compare the bounds check in release code'
                if field.text == b'unwrap_unchecked' and not args.named_children:
                    yield call.start_point.row + 1, 'unsafe', 'try a checked unwrap; compare the branch in release code'
        if node.type != 'let_declaration' or node.parent.type != 'block':
            continue
        name, value, ty = (node.child_by_field_name(k) for k in ('pattern', 'value', 'type'))
        if name is None or name.type != 'identifier' or value is None:
            continue
        function = value.child_by_field_name('function')
        macro = value.child_by_field_name('macro')
        allocation = function is not None and function.text in (
            b'Box::new', b'std::boxed::Box::new', b'alloc::boxed::Box::new',
            b'Arc::new', b'std::sync::Arc::new', b'alloc::sync::Arc::new',
        )
        vector = macro is not None and macro.text == b'vec'
        erased = ty is not None and (ty.type == 'function_type' or (
            ty.type in ('generic_type', 'reference_type') and any(child.type == 'dynamic_type' for child in nodes(ty))
        ))
        if not (allocation or vector or erased):
            continue
        used = [n for sibling in node.parent.named_children if sibling.start_byte >= node.end_byte
                for n in nodes(sibling) if n.text == name.text and n.type == 'identifier']
        if not used:
            continue
        line = node.start_point.row + 1
        if erased:
            if all(n.parent.type in ('call_expression', 'field_expression') for n in used):
                yield line, 'dyn', 'one local initializer; try the concrete type, then check for surviving indirect calls and code-size growth'
            continue
        args = value.child_by_field_name('arguments')
        if (allocation and args is not None
                and [n.type for n in args.named_children] == ['integer_literal']
                and all(n.parent.type == 'unary_expression' and n.parent.text.startswith(b'*')
                        and n.parent.parent.type != 'reference_expression' for n in used)):
            yield line, 'heap', f'{function.text.decode()} of a scalar used only by dereference; try the scalar directly'
        if vector:
            tokens = value.named_children[-1]
            literals = tokens.named_children
            if not literals or not all(n.type == 'integer_literal' for n in literals):
                continue
            try:
                count = int(literals[-1].text) if b';' in tokens.text else len(literals)
                if 1 <= count <= 8 and all(n.parent.type == 'index_expression'
                        and n.parent.named_children[0] == n
                        and n.parent.named_children[-1].type == 'integer_literal'
                        and int(n.parent.named_children[-1].text) < count for n in used):
                    yield line, 'heap', f'{count} literal elements with only literal in-range indexing; try an array'
            except ValueError:
                continue


def source(paths):
    from tree_sitter import Language, Parser
    import tree_sitter_rust

    parser = Parser(Language(tree_sitter_rust.language()))
    for path in paths:
        for file in sorted(path.rglob('*.rs')) if path.is_dir() else [path]:
            for line, kind, action in source_hints(file.read_bytes(), parser):
                print(f'{file}:{line}: REVIEW {kind}: {action}')
    return 0


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    sub = cli.add_subparsers(dest='command', required=True)
    binary = sub.add_parser('artifact', help='screen a linked ELF or thin Mach-O release executable')
    binary.add_argument('artifact')
    binary.add_argument('policy', type=argparse.FileType())
    hints = sub.add_parser('source', help='report narrow, syntax-only hints (not a gate)')
    hints.add_argument('paths', type=Path, nargs='+')
    args = cli.parse_args()
    if args.command == 'source':
        return source(args.paths)
    try:
        cases = [policy(line) for raw in args.policy if (line := raw.strip()) and not line.startswith('#')]
        if not cases:
            raise ValueError('empty policy')
        artifact = Artifact(args.artifact)
    except (ValueError, OSError, ELFError, subprocess.SubprocessError) as error:
        cli.exit(2, f'UNKNOWN: {error}\n')
    result = 0
    for pattern, rules in cases:
        roots = artifact.match(pattern)
        if not roots:
            print(f'UNKNOWN {pattern.pattern}: no emitted instance')
            result = max(result, 2)
            continue
        for root, inline in sorted(roots.items(), key=lambda item: item[0] or 0):
            if root is None:
                print(f'UNKNOWN {pattern.pattern}: inline range has no unique enclosing body')
                result = max(result, 2)
                continue
            for status, rule, detail in artifact.score(root, rules, inline):
                scope = 'inline ranges in' if inline else 'symbol body'
                action = ''
                if status == 'UNKNOWN':
                    action = '; inspect the unresolved edge or supply a matching build with debug/stack metadata'
                if status == 'FAIL':
                    action = '; inspect this witness before changing the budget or implementation'
                print(f'{status} {pattern.pattern} [{scope} {root:#x}] {rule} {detail}{action}'.rstrip())
                result = max(result, {'PASS': 0, 'FAIL': 1, 'UNKNOWN': 2}[status])
    return result


if __name__ == '__main__':
    raise SystemExit(main())
