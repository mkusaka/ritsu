#!/usr/bin/env python3
"""Print a Linux release cost map, or compare two committed runtime trees."""
import argparse
from bisect import bisect_right
from collections import Counter, defaultdict, deque
from dataclasses import dataclass
import os
from pathlib import Path
import platform
import re
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = Path("perf/connmem/Cargo.toml")
HARNESS = (MANIFEST, MANIFEST.with_name("Cargo.lock"), MANIFEST.parent / "src/bin/cost_work.rs",
           *(path.relative_to(ROOT) for path in sorted((ROOT / "crates/scopebudget/src").glob("*.rs"))),
           Path("crates/scopebudget/Cargo.toml"), Path("perf/lse-probe.rs"))
CORES = ("ritsu", "proto-lazy", "tokio")
OPS = ("spawn", "wake", "channel", "timer", "echo", "h1", "ws", "h2")
SYSCALLS = re.compile(r"^(?:__libc_|__)?(?:futex\w*|epoll_\w+|eventfd2?|readv?|writev?|close|accept4?|recv\w*|send\w*|mmap64?|munmap|mprotect|madvise|[gs]etsockopt|socket|connect|bind|listen|shutdown|fcntl64?|ioctl|clock_\w+|nanosleep|sched_\w+|getrandom|syscall|pipe2?|poll|ppoll|clone3?)$")
ALLOCS = re.compile(r"(?:^|::)(?:__(?:rust|rdl|rgl)_(?:alloc(?:_zeroed)?|realloc)|alloc(?:_zeroed)?|realloc|malloc|calloc|posix_memalign|allocate_in|finish_grow|grow_amortized)(?:$|::<)")
LOCKS = re.compile(r"(?:Mutex|RwLock|mutex|rwlock).*(?:lock|read|write|wait)|^futex")
FENCES = {"dmb", "dsb", "isb", "mfence", "lfence", "sfence"}
ARM_RMW = re.compile(r"^(?:cas|swp|(?:ld|st)(?:add|clr|eor|set|smax|smin|umax|umin)|stl?x)[a-z]*$")
FUNCTION = re.compile(r"^([0-9a-f]+) <(.+)>:$")
INSTRUCTION = re.compile(r"^\s+([0-9a-f]+):\s+(\S+)(?:\s+(.*))?$")
TARGET = re.compile(r"(?:^|,\s*)(?:0x)?([0-9a-f]+)\s+<(.+)>$")
HASH = re.compile(r"::h[0-9a-f]{16}(?=\b)")
CLONE = re.compile(r"'\d+(?=\s|$)")


@dataclass(frozen=True)
class Insn:
    address: int
    op: str
    args: str

    @property
    def target(self):
        m = TARGET.search(self.args)
        return int(m[1], 16) if m else None

    @property
    def rmw(self):
        return bool(self.op == "lock" or (self.op.startswith("xchg") and "(" in self.args)
                    or ARM_RMW.fullmatch(self.op))

    @property
    def fence(self):
        return self.op in FENCES

    @property
    def call(self):
        return self.op in ("bl", "blr", "call", "callq")

    @property
    def jump(self):
        return (self.op.startswith(("j", "b.")) or self.op in ("b", "br", "cbz", "cbnz", "tbz", "tbnz", "loop", "loope", "loopne"))

    @property
    def unconditional(self):
        return self.op in ("b", "br", "jmp", "jmpq")

    @property
    def exit(self):
        return self.op.startswith("ret") or self.op in ("ud2", "brk", "hlt")


def disassemble(lines):
    code = {}
    for line in lines:
        if match := FUNCTION.fullmatch(line.strip()):
            address = int(match[1], 16)
            code[address] = (match[2], {})
        elif code and (match := INSTRUCTION.match(line)):
            at = int(match[1], 16)
            # GNU AArch64 objdump annotates conditional branches with // b.any, etc.
            code[address][1][at] = Insn(at, match[2], (match[3] or "").split("//", 1)[0].strip())
    return {at: data for at, data in code.items() if at in data[1]}


def frames(lines, x86):
    """Read fixed CFA offsets; unknown on missing CFI or a non-SP CFA."""
    sizes = {}
    at = None
    for line in lines:
        if match := re.search(r" FDE .* pc=([0-9a-f]+)\.\.[0-9a-f]+", line):
            at = int(match[1], 16)
        elif " CIE " in line or "ZERO terminator" in line:
            at = None
        elif at is not None and (match := re.match(r"\s*[\da-f]+\s+(\S+)", line)):
            low, complete = sizes.get(at, (0, True))
            size = re.fullmatch(r"(?:rsp|sp)\+(\d+)", match[1])
            sizes[at] = (max(low, int(size[1]) - 8 * x86) if size else low, complete and bool(size))
    return sizes


def paths(body):
    """Intra-function local exits and paths after removing backward edges."""
    addresses = list(body)
    start = addresses[0]
    minimum, maximum = {start: 0}, {start: 0}
    ends = []
    loops = 0
    for idx, at in enumerate(addresses):
        if at not in minimum:
            continue
        inst = body[at]
        dest = inst.target if inst.jump else None
        lo, hi = minimum[at] + 1, maximum[at] + 1
        if inst.exit or inst.jump and dest not in body or idx + 1 == len(addresses) and not inst.jump:
            ends.append((lo, hi))
        successors = []
        if not (inst.exit or inst.unconditional) and idx + 1 < len(addresses):
            successors.append(addresses[idx + 1])
        if dest in body:
            if dest <= at:
                loops += 1
            else:
                successors.append(dest)
        for target in successors:
            minimum[target] = min(minimum.get(target, lo), lo)
            maximum[target] = max(maximum.get(target, hi), hi)
    return (min(x[0] for x in ends), max(x[1] for x in ends), loops) if ends else ("?", "?", loops)


def assembly_map(code, stack):
    stats, edges, parents, boundaries = {}, {}, defaultdict(set), {}
    for at, (name, body) in code.items():
        direct = set()
        targets = set()
        rmw = fence = lock = alloc = indirect = unresolved = 0
        syscalls = set()
        for inst in body.values():
            rmw += inst.rmw
            fence += inst.fence
            if inst.op in ("svc", "syscall", "sysenter"):
                syscalls.add("<instruction>")
            if not (inst.call or inst.jump):
                continue
            target = inst.target
            if target is None:
                if inst.op in ("blr", "br") or inst.args.startswith("*"):
                    indirect += 1
                else:
                    unresolved += 1
            elif target in body and not inst.call:
                continue
            elif target in code:
                direct.add(target)
                parents[target].add(at)
                callee = HASH.sub("", code[target][0].split("@")[0])
                targets.add(callee)
                lock += bool(LOCKS.search(callee))
                alloc += bool(ALLOCS.search(callee))
            else:
                # Direct transfer to an unlabeled entry or out of the executable.
                unresolved += 1
        base = name.split("@")[0]
        syscalls |= {n for n in targets | {base} if SYSCALLS.fullmatch(n)}
        lo, hi, loops = paths(body)
        size, complete = stack.get(at, (0, False))
        dynamic_sp = any(re.search(r"^(?:sub|and)\w*$", i.op) and (
            (i.args.startswith("sp, sp, ") and "#" not in i.args) or
            (i.args.endswith(",%rsp") and not i.args.startswith("$")) or
            (i.op.startswith("and") and i.args.endswith(",%rsp"))) for i in body.values())
        stats[at] = (len(body), rmw, fence, lock, alloc, indirect, unresolved,
                     size if complete and not dynamic_sp else f">={size}" if size else "?", lo, hi, loops)
        edges[at] = direct
        boundaries[at] = syscalls | ({"?"} if indirect or unresolved or "@plt" in name else set())
    todo = deque(at for at in code if boundaries[at])
    while todo:
        at = todo.popleft()
        for parent in parents[at]:
            if not boundaries[at] <= boundaries[parent]:
                boundaries[parent].update(boundaries[at])
                todo.append(parent)
    return stats, edges, boundaries


def callgrind(lines, code, *, lock_calls=None, ordered_access=None, sites=None):
    """_Instruction_ records, not line-table totals; one Ir event only."""
    hits, arcs = sites if sites is not None else (None, None)
    addresses = sorted(code)
    strings = {tag: {} for tag in ("ob", "fn")}
    obj = function = "?"
    self_cost, callee_cost, atomics, fences = (Counter() for _ in range(4))
    address = summary = totals = 0
    arc = False
    target_obj = target_fn = "?"

    def position(pos):
        return address if pos == "*" else address + int(pos, 0) if pos.startswith(("+", "-")) else int(pos, 0)

    def locate(obj, fn, at):
        if obj == "cost-work":
            i = bisect_right(addresses, at) - 1
            if i >= 0:
                entry = addresses[i]
                if inst := code[entry][1].get(at):
                    return entry, inst
        return f"[{obj}] {CLONE.sub('', fn)}", None

    positions = None
    for line in lines:
        if line.startswith("positions:"):
            positions = line.split()[1:]
            if positions[0] != "instr":
                raise ValueError(f"expected instruction positions, got {positions}")
        elif line.startswith("events:") and line.split()[1:] != ["Ir"]:
            raise ValueError("expected only Callgrind's Ir event")
        elif line.startswith("summary:"):
            summary += int(line.split()[1])
        elif line.startswith("totals:"):
            totals += int(line.split()[1])
        elif line.startswith(("ob=", "fn=", "cob=", "cfn=")):
            tag, _, name = line.rstrip().partition("=")
            if name.startswith("("):
                key, _, value = name.partition(")")
                names = strings[tag.removeprefix("c")]
                if value:
                    names[key] = value.strip()
                name = names.get(key, "?")
            if tag == "ob":
                obj = Path(name).name
            elif tag == "fn":
                function = name
            elif tag == "cob":
                target_obj = Path(name).name
            elif tag == "cfn":
                target_fn = name
        elif line.startswith("calls="):
            arc = True
            if lock_calls is not None and LOCKS.search(target_fn) and "unlock" not in target_fn:
                lock_calls[CLONE.sub('', target_fn)] += int(line.split()[0].split('=')[1])
            if sites is not None:
                _, pos, *_ = line[6:].split()
                target, _ = locate(target_obj if target_obj != "?" else obj, target_fn, position(pos))
                target_obj = "?"
        elif line and line[0] in "0123456789+-*" and positions:
            pos, *fields = line.split()
            address = position(pos)
            cost = int(fields[len(positions) - 1]) if len(fields) >= len(positions) else 0
            label, inst = locate(obj, function, address)
            if arc:
                callee_cost[label] += cost
                if sites is not None and cost:
                    arcs[label, address, target] += cost
                arc = False
            else:
                self_cost[label] += cost
                if inst is not None:
                    if sites is not None and cost:
                        hits[label, address] += cost
                    atomics[label] += cost * inst.rmw
                    fences[label] += cost * inst.fence
                    if ordered_access is not None and inst.op.startswith(("ldar", "ldapr", "ldaxr", "ldaxp", "stlr")):
                        ordered_access[label] += cost
    summary = summary or totals
    if not summary or abs(summary - self_cost.total()) > max(100, summary * .001):
        raise ValueError(f"incomplete Callgrind data: {self_cost.total()} self Ir, summary {summary}")
    if code and not any(isinstance(key, int) and value for key, value in self_cost.items()):
        raise ValueError("no Callgrind instruction addresses match the linked executable (PIE?)")
    inclusive = self_cost.copy()
    inclusive.update(callee_cost)
    return self_cost, inclusive, atomics, fences


def trace_counts(text):
    calls = Counter()
    for line in text.splitlines():
        fields = line.split()
        if len(fields) in (5, 6) and fields[0].replace(".", "").isdigit():
            calls[fields[-1]] = int(fields[3])
    if not calls or calls.pop("total", None) != calls.total():
        raise ValueError("incomplete strace summary")
    return calls


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, **kwargs)


def toolchain():
    return os.environ.get("COST_TOOLCHAIN", "stable")


def build_command(root, out, counted=False, gate=False, toolchain=None):
    env = {"CARGO_INCREMENTAL": "0", "RUSTFLAGS": "-C force-unwind-tables=yes",
           "CARGO_PROFILE_RELEASE_DEBUG": "0"}
    # Non-PIE applies only to the executable, not to proc macros (shared libraries).
    args = ["cargo", "+" + (toolchain or os.environ.get("COST_TOOLCHAIN", "stable")), "rustc",
            "--locked", "--release", "--manifest-path", str(root / MANIFEST),
            "--no-default-features", "--features", ("cost-counts" if counted else "cost-map") + (",cost-gate" if gate else ""),
            "--bin", "cost-work"]
    if out is not None:
        args += ["--target-dir", str(out)]
    args += ["--", "-C", "relocation-model=static", "-C", "link-arg=-no-pie"]
    if gate:
        args += ["--cfg", "costgate_clock", "-C", "link-arg=-Wl,--wrap=clock_gettime"]
    return args, env


def build(root, out, counted=False, gate=False, *, feature=None):
    args, env = build_command(root, out, counted, gate, toolchain())
    if feature is not None:
        args[args.index("--features") + 1] = feature + (",cost-gate" if gate else "")
    run(*args, env=os.environ | env, stdout=2)
    return out / "release/cost-work"


def sample(binary, counter_bin, op, core, n, scratch, code):
    cmd = (binary, core, op, str(n))
    cg, trace = scratch / "callgrind", scratch / "strace"
    run("valgrind", "-q", "--tool=callgrind", "--dump-instr=yes", "--error-exitcode=97",
        f"--callgrind-out-file={cg}", *cmd, stdout=2, timeout=120)
    with cg.open() as lines:
        ir = callgrind(lines, code)
    cg.unlink()
    run("strace", "-fqc", "-o", trace, *cmd, stdout=2, timeout=120)
    syscalls = trace_counts(trace.read_text())
    result = run(counter_bin, core, op, str(n), stdout=subprocess.PIPE, timeout=120).stdout
    counters = Counter({name: int(value) for _, name, value in (
        line.split(",") for line in result.splitlines() if line.startswith("count,"))})
    if not counters or f"ok,{core},{op},{n}" not in result.splitlines():
        raise ValueError("incomplete operation counts")
    return ir, syscalls, counters


def scaled(before, after, n):
    return {k: (after[k] - before[k]) / n for k in after.keys() | before.keys()}


def reached(roots, edges):
    visited, todo = set(), list(roots)
    while todo:
        at = todo.pop()
        if at not in visited:
            visited.add(at)
            todo.extend(edges[at] - visited)
    return visited


def cost_map(binary, counter_bin, scratch, options):
    arch = platform.machine()
    if arch not in ("x86_64", "aarch64"):
        raise ValueError(f"no instruction classifier for {arch}")
    asm = run("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", binary, stdout=subprocess.PIPE).stdout
    code = disassemble(asm.splitlines())
    cfi = run("readelf", "--debug-dump=frames-interp", binary, stdout=subprocess.PIPE).stdout
    stats, edges, stops = assembly_map(code, frames(cfi.splitlines(), arch == "x86_64"))
    results = {}
    for op in options.operation:
        for core in options.core:
            a, sa, ca = sample(binary, counter_bin, op, core, options.n, scratch, code)
            b, sb, cb = sample(binary, counter_bin, op, core, options.n * 2, scratch, code)
            observed = set(a[0]) | set(b[0])
            names = reached((k for k in observed if isinstance(k, int)), edges) | observed
            diff = [scaled(p, q, options.n) for p, q in zip(a, b, strict=True)]
            rows = defaultdict(lambda: [None, 0., 0., 0., 0.])
            for key in names:
                name = HASH.sub("", code[key][0] if isinstance(key, int) else key)
                if key in stats:
                    # Do not sum code size when multiple morphs have the same pretty name.
                    name += f" @ {key:x}"
                    row = (stats[key], ",".join(sorted(stops[key])) or "-")
                else:
                    row = None
                record = rows[name]
                record[0] = row
                for index, vector in enumerate(diff, 1):
                    record[index] += vector.get(key, 0.)
            results[op, core] = (rows, scaled(sa, sb, options.n), scaled(ca, cb, options.n))
    return results


def loop_input(name, backedges):
    """Known source variables for the named benchmark roots, not machine proofs."""
    if backedges == "?":
        return "?"
    if not backedges:
        return "-"
    for pattern, drivers in (
        (r"cost_work::(Runtime::spawn_join|channel_turn|timer_cancel|external_wake)", "operations / wake retries"),
        (r"cost_work::(echo|exchange|native|reference|hyper_service)", "replies / frames / short I/O"),
        (r"::Shared::(work|keep_watch)", "worker turns before shutdown"),
        (r"::(decode|scan_line|push_header)|memcpy|memmove", "input bytes / fields / frames"),
        (r"lock_contended", "contention / retries"),
    ):
        if re.search(pattern, name):
            return drivers
    return "?"


def shown(results, top):
    print("op\tcore\tfunction\tinsns\tRMW\tfences\tlock-sites\talloc-sites\tindirect-sites\tunresolved-direct-sites\tCFA-B\tmin-local\tmax-acyclic-local\tbackedges\tloop-input\tmay-syscalls\tself-Ir/op\tinclusive-Ir/op\tRMW/op(ELF)\tfences/op(ELF)")
    for (op, core), (rows, syscalls, counts) in results.items():
        print(f"# {op}/{core}: {sum(r[1] for r in rows.values()):.2f} Ir/op, "
              f"{sum(r[3] for r in rows.values()):.2f} RMW/op (linked ELF only), "
              f"{sum(r[4] for r in rows.values()):.2f} fences/op (linked ELF only), {sum(syscalls.values()):.2f} syscalls/op")
        print("# syscalls/op: " + ", ".join(f"{k}={v:.2f}" for k, v in sorted(syscalls.items()) if v))
        print("# counts/op: " + ", ".join(f"{k}={v:.2f}" for k, v in sorted(counts.items()) if v or k in ("allocations", "reallocations")))
        if op == "wake":
            print("# harness waker invocations/op: 1 (one producer call; not an OS wake)")
        ordered = sorted(rows.items(), key=lambda pair: (-abs(pair[1][1]), -abs(pair[1][2]), pair[0]))
        for name, (static, *dynamic) in ordered[:top]:
            insns, sys = static or (("?",) * 11, "?")
            print(op, core, name, *insns, loop_input(name, insns[-1]), sys,
                  *(f"{x:.2f}" for x in dynamic), sep="\t")


def comparison(old, new, top):
    def aggregate(rows):
        merged = defaultdict(lambda: [0.] * 5)
        for name, (static, *dynamic) in rows.items():
            name = name.rsplit(" @ ", 1)[0]
            for i, value in enumerate((static[0][0] if static else 0, *dynamic)):
                merged[name][i] += value
        return merged

    print("op\tcore\tfunction\tΔ ELF insns\tΔ self Ir/op\tΔ inclusive Ir/op\tΔ ELF RMW/op\tΔ ELF fences/op")
    for key, (rows, calls, counts) in new.items():
        before_rows, before_calls, before_counts = old[key]
        a, b = aggregate(before_rows), aggregate(rows)
        changes = [(name, [y - x for x, y in zip(a[name], b[name], strict=True)]) for name in a.keys() | b.keys()]
        print(f"# {'/'.join(key)}: Δ Ir/op={sum(delta[1] for _, delta in changes):+.2f}; Δ syscalls/op={sum(calls.values()) - sum(before_calls.values()):+.2f}; Δ allocations/op={counts.get('allocations', 0) - before_counts.get('allocations', 0):+.2f}")
        ordered = sorted((r for r in changes if any(r[1])), key=lambda r: (-r[1][1], -r[1][2], -r[1][0], r[0]))
        for name, delta in ordered[:top]:
            print(*key, name, *(f"{x:+.2f}" for x in delta), sep="\t")


def archived(ref, source, *, legacy=True, extra=()):
    # Archive, not checkout: this never changes refs, the index or another worktree.
    sha = run("git", "-C", ROOT, "rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}", stdout=subprocess.PIPE).stdout.strip()
    source.mkdir()
    p = subprocess.Popen(["git", "-C", ROOT, "archive", sha], stdout=subprocess.PIPE)
    with p.stdout:
        extract = subprocess.run(["tar", "-xf", "-", "-C", source], stdin=p.stdout)
    extract.check_returncode()
    if p.wait():
        raise RuntimeError(f"cannot archive {sha}")
    if not legacy:
        return sha
    for path in (*HARNESS, *extra):
        target = source / path
        if not target.resolve().is_relative_to(source.resolve()):
            raise ValueError(f"harness path escapes the archive: {path}")
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / path, target)
    # Archived comparisons use only legacy arms, including refs before owned queues.
    manifest = source / MANIFEST
    manifest.write_text("".join(line for line in manifest.read_text().splitlines(keepends=True)
                                if not line.startswith("echo-cost =")))
    return sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--operation", choices=OPS + ("rest", "light"), action="append", help="repeat to select several")
    parser.add_argument("--core", choices=CORES, action="append", help="repeat to select several")
    parser.add_argument("--n", type=int, default=200, help="N in the (2N - N) / N comparison")
    parser.add_argument("--top", type=int, help="limit function rows (default: all)")
    parser.add_argument("--compare", nargs=2, metavar=("BASE", "HEAD"))
    parser.add_argument("--wake-counts", action="store_true", help="native diagnostic counts, no instruction or timing data")
    parser.add_argument("--patrol-ms", type=int, default=1,
                        help="prototype worker patrol interval for native counts only (diagnostic, not a default)")
    args = parser.parse_args()
    if args.patrol_ms < 1 or args.patrol_ms != 1 and not args.wake_counts:
        parser.error("--patrol-ms needs a positive interval and --wake-counts")
    if args.n < 1 or args.top is not None and args.top < 1:
        parser.error("--n and --top must be positive")
    args.core = args.core or CORES
    args.operation = args.operation or (("rest", "light") if args.wake_counts else OPS)
    tools = ("cargo", "git", "tar") if args.wake_counts else ("cargo", "git", "tar", "valgrind", "strace", "objdump", "readelf")
    if platform.system() != "Linux" or any(not shutil.which(t) for t in tools):
        parser.error(f"requires Linux with {', '.join(tools)}")
    with tempfile.TemporaryDirectory(prefix="cost-map-") as tmp:
        work = Path(tmp)
        results = []
        states = []
        lse = runpy.run_path(str(ROOT / 'perf/lse-receipt.py')) if platform.machine() == 'aarch64' else None
        if lse is not None and args.compare and not args.wake_counts:
            os.environ['COST_TOOLCHAIN'] = lse['COMPARE_RUST']
        for i, ref in enumerate(args.compare or [None]):
            source = work / "source" if ref else ROOT
            sha = archived(ref, source) if ref else run("git", "-C", ROOT, "rev-parse", "HEAD", stdout=subprocess.PIPE).stdout.strip() + "+worktree"
            print(f"# {sha} {platform.machine()} toolchain={toolchain()}", flush=True)
            if args.wake_counts:
                counted = build(source, work / f"target-{i}", counted=True)
                for op in args.operation:
                    for core in args.core:
                        replies = args.n * (8 if op == "rest" else 1)
                        print(f"# {sha} {core}/{op} n={args.n} operations={replies} patrol-ms={args.patrol_ms}", flush=True)
                        run(counted, core, op, str(args.n), timeout=120,
                            env=os.environ | {"COST_PATROL_MS": str(args.patrol_ms)})
            else:
                binary = build(source, work / f"target-{i}")
                if lse is not None:
                    state = lse['receipt'](binary)
                    print(f'# outlined-atomic LSE: {state}', flush=True)
                    states.append(state)
                    if args.compare:
                        lse['require_match'](states)
                # Keep the uninstrumented executable while reusing the dependency artifacts.
                saved = work / "cost-work"
                shutil.copyfile(binary, saved)
                saved.chmod(0o755)
                counted = build(source, work / f"target-{i}", counted=True)
                if lse is not None and args.compare:
                    counted_state = lse['receipt'](counted)
                    print(f'# allocation-counting LSE: {counted_state}', flush=True)
                    states.append(counted_state)
                    lse['require_match'](states)
                results.append(cost_map(saved, counted, work, args))
            shutil.rmtree(work / f"target-{i}")
            if ref:
                shutil.rmtree(source)
        if len(results) == 2:
            comparison(*results, args.top)
        elif results:
            shown(results[0], args.top)


if __name__ == "__main__":
    main()
