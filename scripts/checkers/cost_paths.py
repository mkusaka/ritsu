"""Control-flow scopes for costlint. No source, profile or process inspection."""
from collections import defaultdict
from dataclasses import dataclass, field
from functools import cache
from graphlib import CycleError, TopologicalSorter
import re

import capstone as cs
from capstone import arm64, x86
from elftools.construct import ConstructError
from elftools.dwarf.callframe import FDE
from elftools.dwarf.structs import DWARFStructs

LEVELS = ('allow', 'warn', 'deny')
SCOPES = ('normal', 'panic', 'unwind', 'cold')
NORETURN = re.compile(r'^(_Unwind_Resume|abort|_Exit|exit|__stack_chk_fail)$')
COLD = re.compile(r'(?:^\.text\.unlikely|\.cold(?:\.[0-9]+)?$|\(\.cold\.[0-9]+\)$)')


@dataclass
class Assumption:
    owner: re.Pattern
    offset: int
    machine: bytes
    reason: str


def assumption(text):
    line, sep, reason = text.partition(';')
    parts = line.split()
    if not sep or not reason.strip() or len(parts) != 4 or not re.fullmatch(r'\+0x[0-9a-fA-F]+', parts[2]):
        raise ValueError('expected assume OWNER_REGEX +0xOFFSET HEX_BYTES; REASON')
    raw = bytes.fromhex(parts[3])
    if not raw:
        raise ValueError('empty assumption fingerprint')
    return Assumption(re.compile(parts[1]), int(parts[2][1:], 16), raw, reason.strip())


def landing_pads(elf, dwarf):
    """Use pyelftools' FDE/LSDA pointers, then read the Itanium call-site table."""
    section = elf.get_section_by_name('.gcc_except_table')
    pads, bad = defaultdict(set), set()
    if section is None or not dwarf.has_EH_CFI():
        return pads, bad, False
    from io import BytesIO

    data = BytesIO(section.data())
    s = DWARFStructs(little_endian=True, dwarf_format=32, address_size=8)
    encodings = {1: s.the_Dwarf_uleb128, 2: s.Dwarf_uint16('value'),
                 3: s.Dwarf_uint32('value'), 4: s.Dwarf_uint64('value')}
    for fde in dwarf.EH_CFI_entries():
        if not isinstance(fde, FDE) or fde.lsda_pointer is None:
            continue
        root = fde['initial_location']
        start = fde.lsda_pointer - section['sh_addr']
        try:
            data.seek(start)
            if data.read(1) != b'\xff':
                raise ValueError('unsupported nondefault LPStart')
            if data.read(1) != b'\xff':
                s.the_Dwarf_uleb128.parse_stream(data)  # Type table offset; actions are not read.
            encoding = encodings[int.from_bytes(data.read(1), 'little')]
            size = s.the_Dwarf_uleb128.parse_stream(data)
            end = data.tell() + size
            if end > section.data_size:
                raise ValueError('truncated call-site table')
            while data.tell() < end:
                at, length, pad = (encoding.parse_stream(data) for _ in range(3))
                s.the_Dwarf_uleb128.parse_stream(data)  # Action entry, possibly cleanup-only.
                if max(at + length, pad) > fde['address_range'] or data.tell() > end:
                    raise ValueError('call-site offset is outside the FDE')
                if pad:
                    pads[root].add(root + pad)
        except (KeyError, ValueError, ConstructError):
            bad.add(root)
    base = section['sh_addr']
    # An unsupported CIE or LSDA for one function must not imply that its pads are empty.
    return pads, bad, bool(base)


@dataclass
class Node:
    next: tuple = ()
    target: int | None = None
    indirect: bytes = b''
    rmw: int = 0
    end: str = ''
    gap: str = ''
    cold: bool = False


@dataclass
class Result:
    count: int = 0
    hits: dict = field(default_factory=dict)
    gaps: set = field(default_factory=set)
    used: set = field(default_factory=set)
    reaches: bool = False
    projected: bool = False


def reachable(graph, entries):
    seen, queue = set(), list(entries)
    while queue:
        a = queue.pop()
        if a not in seen:
            seen.add(a)
            queue.extend(graph.get(a, ()))
    return seen


def collapse_pure_cycles(pred, pure):
    """An SCC wholly outside the counted inline ranges can contribute zero once."""
    forward = defaultdict(list)
    for a, sources in pred.items():
        for source in sources:
            forward[source].append(a)
    done, order = set(), []
    for root in pred:
        if root in done:
            continue
        done.add(root)
        todo = [(root, iter(forward[root]))]
        while todo:
            a, edges = todo[-1]
            for b in edges:
                if b not in done:
                    done.add(b)
                    todo.append((b, iter(forward[b])))
                    break
            else:
                order.append(a)
                todo.pop()
    done, representative = set(), {}
    for head in reversed(order):
        if head in done:
            continue
        cycle = {head}
        todo = [head]
        while todo:
            for a in pred[todo.pop()] - cycle - done:
                cycle.add(a)
                todo.append(a)
        done.update(cycle)
        if cycle <= pure and (len(cycle) > 1 or head in pred[head]):
            representative.update(dict.fromkeys(cycle, head))
    collapsed = defaultdict(set)
    for a, sources in pred.items():
        dest = representative.get(a, a)
        collapsed[dest].update(representative.get(p, p) for p in sources
                               if p not in representative or representative[p] != dest)
    return collapsed


def loop_free(graph, pure):
    """Delete only back edges whose target dominates their source.

    A simple path starting at an entry cannot follow such an edge: it would
    revisit the dominator. Remaining (irreducible) cycles are unknown.
    """
    nodes = list(graph)
    index = {a: 1 << n for n, a in enumerate(nodes)}
    pred = {a: set() for a in nodes}
    for a, successors in graph.items():
        for b in successors:
            pred[b].add(a)
    try:
        return list(TopologicalSorter(pred).static_order()), pred
    except CycleError:
        pass
    mask = (1 << len(nodes)) - 1
    dom = dict.fromkeys(nodes, mask)
    dom[None] = index[None]
    while True:
        changed = False
        for a in nodes:
            if a is None:
                continue
            value = mask
            for p in pred[a]:
                value &= dom[p]
            value |= index[a]
            if value != dom[a]:
                dom[a] = value
                changed = True
        if not changed:
            break
    for b in pred:
        pred[b] = {a for a in pred[b] if not dom[a] & index[b]}
    try:
        return list(TopologicalSorter(pred).static_order()), pred
    except CycleError:
        pred = collapse_pure_cycles(pred, pure)
        return list(TopologicalSorter(pred).static_order()), pred


def project_inline(graph, chosen, keep):
    """Shortcut: project zero-cost enclosing code only after the exact CFG fails.

    A simple concrete path projects to a simple selected path. The reverse is
    not guaranteed: two projected edges may reuse an omitted instruction.
    """
    terminal = -1
    selected = {None, *keep}
    reduced = {}
    for a in selected:
        seen, dest = set(), set()
        queue = list(graph[a])
        while queue:
            b = queue.pop()
            if b in selected:
                dest.add(b)
            elif b not in seen:
                seen.add(b)
                if b in chosen:
                    dest.add(terminal)
                queue.extend(graph[b])
        reduced[a] = tuple(sorted(dest))
    if any(terminal in succ for succ in reduced.values()):
        reduced[terminal] = ()
    return reduced, (chosen & selected) | (reduced.keys() & {terminal})


class Paths:
    def __init__(self, artifact, assumes, forbid):
        self.a = artifact
        self.forbid = forbid
        self.assumes = {}
        self.used = set()
        self.active = set()
        for rule in assumes:
            owners = [a for a, names in self.a.names.items() if a in self.a.bodies
                      and any(rule.owner.fullmatch(name) for name in names)]
            if len(owners) != 1:
                raise ValueError(f'assumption owner {rule.owner.pattern} matched {len(owners)} bodies')
            root, = owners
            pc = root + rule.offset
            node = self.flow(root).get(pc)
            if node is None or not node.indirect or node.indirect != rule.machine:
                raise ValueError(f'stale assumption {rule.owner.pattern}+{rule.offset:#x}: expected indirect instruction {rule.machine.hex()}')
            if pc in self.assumes:
                raise ValueError(f'duplicate assumption at {pc:#x}')
            self.assumes[pc] = rule

    def names(self, a):
        return self.a.names.get(a) or {self.a.imports.get(a, '')}

    def classes(self, a):
        return {key: name for key, pattern in self.forbid.items()
                if (name := next((n for n in sorted(self.names(a)) if pattern.search(n)), ''))}

    @cache
    def flow(self, root):
        a = self.a
        if root not in a.bodies or root in a.ambiguous:
            return {}
        sec, size = a.bodies[root]
        base, data = a.sections[sec]
        end = root + size
        flow = {}
        for ins in a.dis.disasm(data[root - base:end - base], root):
            pc = ins.address
            fall = pc + ins.size
            m = ins.mnemonic
            n = Node((fall,))
            if a.x86:
                n.rmw = int(0xf0 in ins.prefix or m == 'xchg' and any(o.type == x86.X86_OP_MEM for o in ins.operands))
                operand_type = x86.X86_OP_IMM
            else:
                n.rmw = int(bool(re.fullmatch(r'(?:cas|swp|ld(?:add|clr|eor|set|smax|smin|umax|umin)|st(?:add|clr|eor|set|smax|smin|umax|umin))[a-z0-9]*|stl?x[pr][bh]?', m)))
                operand_type = arm64.ARM64_OP_IMM
            if ins.group(cs.CS_GRP_RET) or m in ('ret', 'retab', 'retaa'):
                n.next, n.end = (), 'return'
            elif m in ('ud2', 'brk', 'udf'):
                n.next, n.end = (), 'trap'
            elif m in ('syscall', 'sysenter', 'int', 'int3', 'into', 'svc', 'hvc', 'smc'):
                n.gap = m
            elif (ins.group(cs.CS_GRP_JUMP) or ins.group(cs.CS_GRP_CALL) or ins.group(cs.CS_GRP_BRANCH_RELATIVE)
                  or not a.x86 and m.startswith(('cb', 'tb', 'bl', 'br'))):
                call = ins.group(cs.CS_GRP_CALL) or not a.x86 and m.startswith('bl')
                jump = m in ('jmp', 'b', 'br', 'braa', 'braaz', 'brab', 'brabz')
                dest = ins.operands[-1] if ins.operands else None
                if dest is not None and dest.type == operand_type:
                    n.target = dest.imm
                elif (a.x86 and dest is not None and dest.type == x86.X86_OP_MEM
                      and dest.mem.base == x86.X86_REG_RIP and dest.mem.index == dest.mem.segment == 0):
                    n.target = a.got.get(fall + dest.mem.disp)
                if not call and n.target is not None and root <= n.target < end:
                    n.next = (n.target,) if jump else (fall, n.target)
                    n.target = None
                elif not call and not jump:
                    n.gap = 'conditional transfer out of body'
                else:
                    if n.target is None:
                        n.indirect = bytes(ins.bytes)
                    else:
                        names = self.names(n.target)
                        n.cold = self.is_cold(n.target)
                        if any(self.forbid['panic'].search(s) for s in names):
                            n.next, n.end = (), 'panic'
                        elif any(NORETURN.fullmatch(s) for s in names):
                            n.next, n.end = (), 'unwind' if '_Unwind_Resume' in names else 'trap'
                    if jump and not n.end:
                        n.next, n.end = (), 'return'
            flow[pc] = n
        return flow

    def is_cold(self, root):
        section = self.a.bodies.get(root, (None, 0))[0]
        return any(COLD.search(name) for name in (*self.names(root), self.a.section_names.get(section, '')))

    def scan(self, root, scope, ranges):
        result = self.walk(root, scope, ranges)
        self.used.update(result.used)
        return result

    @cache
    def walk(self, root, scope='normal', ranges=()):
        if root in self.active:
            return Result(gaps={f'{root:#x}: recursive call'}, reaches=True)
        self.active.add(root)
        try:
            return self.walk_body(root, scope, ranges)
        finally:
            self.active.remove(root)

    def walk_body(self, root, scope, ranges):
        flow = self.flow(root)
        if not flow:
            return Result(gaps={f'{root:#x}: missing body'}, reaches=True)
        if scope == 'unwind':
            if not self.a.has_pads or root in self.a.bad_pads or not self.a.pads.get(root):
                return Result(gaps={f'{root:#x}: no supported landing-pad table for this body'})
            entries = tuple(self.a.pads[root])
        else:
            entries = (root,)
        cold_entry = self.is_cold(root)
        if scope == 'normal' and cold_entry:
            return Result()
        structural = {pc: n.next if scope != 'normal' or not n.cold else () for pc, n in flow.items()}
        seen = reachable(structural, entries)
        chosen = {pc for pc in seen if pc not in flow or flow[pc].gap or (
            flow[pc].end == 'return' and (scope in ('normal', 'unwind') and not (scope == 'normal' and flow[pc].cold)
                                         or scope == 'cold' and (cold_entry or flow[pc].cold))
            or scope == 'panic' and flow[pc].end == 'panic'
            or scope == 'unwind' and flow[pc].end in ('unwind', 'panic', 'trap')
            or scope == 'cold' and flow[pc].cold
        )}
        def live_nodes():
            reachable_from_entry = reachable(structural, entries)
            reverse = defaultdict(set)
            for pc in reachable_from_entry:
                for dest in structural.get(pc, ()):
                    reverse[dest].add(pc)
            return reachable(reverse, chosen & reachable_from_entry)

        live = live_nodes()
        if not live:
            return Result()
        calves = {}
        for pc in sorted(live & flow.keys()):
            n = flow[pc]
            if n.target is None or n.end in ('panic', 'unwind', 'trap'):
                continue
            if ranges and not any(lo <= pc < hi for lo, hi in ranges):
                continue
            callee = self.walk(n.target, 'cold' if n.cold else 'normal')
            calves[pc] = callee
            if not callee.reaches and not callee.gaps and scope != 'cold':
                structural[pc] = ()
                chosen.discard(pc)
        live = live_nodes()
        if not live:
            return Result()
        graph = {pc: tuple(b for b in structural.get(pc, ()) if b in live) for pc in sorted(live)}
        graph[None] = tuple(e for e in entries if e in live)
        pure = {pc for pc in live & flow.keys() if ranges and pc not in chosen and not flow[pc].gap
                and not any(lo <= pc < hi for lo, hi in ranges)}
        out = Result(reaches=True)
        try:
            order, pred = loop_free(graph, pure)
        except CycleError:
            if scope != 'normal' or not ranges:
                return Result(gaps={f'{root:#x}: irreducible cycle in the selected paths'}, reaches=True)
            keep = {pc for pc in live if pc not in flow or flow[pc].gap
                    or flow[pc].end == 'return' and flow[pc].indirect
                    or any(lo <= pc < hi for lo, hi in ranges)}
            graph, chosen = project_inline(graph, chosen, keep)
            try:
                order, pred = loop_free(graph, set())
            except CycleError:
                return Result(gaps={f'{root:#x}: irreducible cycle in the projected inline paths'}, reaches=True)
            out.projected = True
        best = {None: 0}
        inline = self.a.inline[root]
        complete_paths = reachable(pred, chosen & pred.keys())
        touched = not ranges
        for pc in order:
            if pc is None or pc not in complete_paths or not (valid := [best[p] for p in pred[pc] if p in best]):
                continue
            score = max(valid)
            if out.projected and pc == -1:
                best[pc] = score
                continue
            if pc not in flow:
                out.gaps.add(f'{pc:#x}: undecoded successor')
                best[pc] = score
                continue
            n = flow[pc]
            if ranges and not any(lo <= pc < hi for lo, hi in ranges):
                best[pc] = score
                if n.gap or n.end == 'return' and n.indirect:
                    out.gaps.add(f'{pc:#x}: unresolved enclosing-body control flow')
                continue
            touched = True
            score += n.rmw
            if n.gap:
                out.gaps.add(f'{pc:#x}: {n.gap}')
            for lo, hi, names in inline:
                if lo <= pc < hi:
                    for key, pattern in self.forbid.items():
                        if key != 'panic' and key not in out.hits and (name := next((s for s in names if pattern.search(s)), '')):
                            out.hits[key] = f'{pc:#x}: {name} (inlined)'
            if n.indirect:
                if pc in self.assumes:
                    out.used.add(pc)
                else:
                    out.gaps.add(f'{pc:#x}: indirect transfer, bytes {n.indirect.hex()}')
            elif n.target is not None:
                labels = self.classes(n.target)
                for key, name in labels.items():
                    if key != 'panic' or n.end == 'panic':
                        out.hits.setdefault(key, f'{pc:#x} -> {n.target:#x}: {name}')
                if (callee := calves.get(pc)) is not None:
                    score += callee.count
                    out.projected |= callee.projected
                    out.gaps.update(callee.gaps)
                    out.used.update(callee.used)
                    for key, witness in callee.hits.items():
                        out.hits.setdefault(key, f'{pc:#x} -> {witness}')
            best[pc] = score
        complete = [best[pc] for pc in chosen if pc in best]
        out.reaches = bool(complete) and touched
        out.count = max(complete, default=0)
        return out

    def verdict(self, root, scope, rule, ranges):
        try:
            result = self.scan(root, scope, ranges)
        except RecursionError:
            return 'inconclusive', 'static call chain exceeds the analysis depth', set()
        kind, _, limit = rule.partition('<=')
        if rule in result.hits:
            return 'over', result.hits[rule], result.used
        if result.gaps:
            return 'inconclusive', f'{min(result.gaps)} ({len(result.gaps)} unresolved)', result.used
        if not result.reaches:
            return 'inconclusive', 'no identified path of this kind', result.used
        if kind == 'stack':
            return 'inconclusive', 'per-path stack analysis is not supported; use the whole-body stack screen', result.used
        if kind == 'rmw':
            if result.projected:
                status = 'inconclusive' if result.count > int(limit) else 'pass'
                return status, f'{result.count} RMWs, conservative upper bound after inline path projection', result.used
            return ('over' if result.count > int(limit) else 'pass'), f'{result.count} RMWs on the longest simple selected path', result.used
        return 'pass', 'no named witness on selected paths', result.used
