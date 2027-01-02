#!/usr/bin/env python3
"""Explain static costs in a Cargo release build, without installing a profiler."""
import argparse
from collections import Counter, defaultdict, deque
from dataclasses import dataclass
from difflib import unified_diff
from functools import cached_property
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import textwrap

ROOT = Path(__file__).resolve().parents[1]
WRAPPER = 'RITSU_IR_DEBUG_CAPTURE'
EMITS = ('llvm-ir', 'asm', 'mir')
SCHEMA = '1'
HASH = re.compile(r'::h[0-9a-f]{16}\b|\[[0-9a-f]{16}\]|\.llvm\.\d+')
SYMBOL = r'[-\w.$]+'
DEF = re.compile(rb'^; ([^\n]+)\n(?:; Function Attrs: [^\n]*\n)?define [^\n@]*@"?([-\w.$]+)"?\(', re.M)
META = re.compile(rb'^!(\d+) = (.*)$', re.M)
ASM_END = re.compile(rb'^\s*\.cfi_endproc\b|^\s*\.size\s|^_[_A-Za-z][\w.$]*:', re.M)
MISS = re.compile(r"^(.+?:\d+:\d+) inline \(missed\): '?([^' ]+)'? (?:will not be|not) inlined into '?([^' ]+)'? because (.+)$")
SOURCE_LIMIT = 18


def arg_value(args, name):
    return args[args.index(name) + 1] if name in args else ''


def artifact_key(manifest, crate, kind):
    return hashlib.sha256(f'{manifest}\0{crate}\0{kind}'.encode()).hexdigest()


def capture():
    """Cargo's rustc wrapper: capture local targets, not crates.io/build scripts."""
    config = json.loads(os.environ[WRAPPER])
    rustc, *args = sys.argv[1:]
    manifest = Path(os.environ.get('CARGO_MANIFEST_DIR', '/')).resolve()
    crate = arg_value(args, '--crate-name')
    kind = arg_value(args, '--crate-type') or 'bin'
    if (not any(manifest.is_relative_to(Path(path)) for path in config['roots'])
            or not crate or kind == 'proc-macro' or crate == 'build_script_build'):
        os.execvp(rustc, [rustc, *args])
    emit = next((a for a in args if a.startswith('--emit=')), '')
    # Cargo may use metadata-only invocations; they have no optimized body.
    if 'link' not in emit.removeprefix('--emit=').split(','):
        os.execvp(rustc, [rustc, *args])
    out = Path(arg_value(args, '--out-dir'))
    suffix = next((a.split('=', 1)[1] for a in args if a.startswith('extra-filename=')), '')
    prefix = crate + suffix
    for path in out.glob(prefix + '*'):
        if path.name.startswith(prefix + '.') and path.suffix in ('.ll', '.s', '.mir'):
            path.unlink()
    receipt = Path(config['receipts']) / artifact_key(manifest, crate, kind)
    # Preserve Cargo's codegen settings; full debug metadata adds source and type layout.
    args[args.index(emit)] += ',' + ','.join(EMITS)
    with receipt.with_suffix('.remarks').open('w') as remarks:
        with subprocess.Popen([rustc, *args, '-Cdebuginfo=2', '-Cremark=inline'], stderr=subprocess.PIPE) as proc:
            for line in proc.stderr:
                if b'inline (missed):' in line or b'inline (success):' in line or b'inline (analysis):' in line:
                    if b'inline (missed):' in line:
                        remarks.write(json.loads(line)['message'] + '\n' if line.startswith(b'{') else line.decode(errors='replace'))
                else:
                    sys.stderr.buffer.write(line)
        if proc.returncode:
            return proc.returncode
    modules = {}
    for path in sorted(out.glob(prefix + '*.ll')):
        with path.open('rb') as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
            modules[str(path)] = [(m[1].decode(), m[2].decode(), m.start()) for m in DEF.finditer(data)]
    receipt.write_text(json.dumps(modules))
    return 0


def command(args, cwd, **options):
    return subprocess.run(args, cwd=cwd, check=True, **options)


def git(*args):
    return command(['git', *args], ROOT, stdout=subprocess.PIPE, text=True).stdout.strip()


def snapshot(base, cache):
    root = cache / base / 'repo'
    if not root.is_dir():
        root.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root.parent) as tmp, tempfile.TemporaryFile() as archive:
            command(['git', 'archive', base], ROOT, stdout=archive)
            archive.seek(0)
            command(['tar', 'xf', '-'], tmp, stdin=archive)
            try:
                Path(tmp).rename(root)
            except OSError:
                if not root.is_dir():
                    raise
    return root


def write_if_changed(path, data):
    if not path.exists() or path.read_bytes() != data:
        path.write_bytes(data)


def build(root, cache, opts):
    env = os.environ.copy()
    extra = []
    manifest, package = opts.manifest_path, opts.package
    target = next(([kind, value] for kind, value in (('--bin', opts.bin), ('--example', opts.example), ('--test', opts.test)) if value), ['--lib'])
    flags = ['--locked']
    roots = [root]
    cwd = root
    if opts.same_code:
        harness = cache / 'same-code'
        app = harness / 'app'
        (app / 'src').mkdir(parents=True, exist_ok=True)
        repo = harness / 'repo'
        if not repo.is_symlink():
            repo.symlink_to(root, target_is_directory=True)
        for src, dest in [('same-code.toml', 'Cargo.toml'), ('same-code.rs', 'src/main.rs')]:
            write_if_changed(app / dest, (ROOT / 'scripts/fixtures' / src).read_bytes())
        lock = (ROOT / 'Cargo.lock').read_bytes()
        if not (app / 'Cargo.lock').exists() or not (app / 'input.lock').exists() or (app / 'input.lock').read_bytes() != lock:
            (app / 'Cargo.lock').write_bytes(lock)
            (app / 'input.lock').write_bytes(lock)
        manifest, target, package, flags = app / 'Cargo.toml', ['--bin', 'app'], None, []
        roots.append(app)
        cwd = app
    elif opts.costgate:
        # Use the measurement recipe, including its executable-only linker flags.
        recipe = runpy.run_path(str(ROOT / 'perf/cost-map.py'))
        args, overrides = recipe['build_command'](root, None, gate=True, toolchain=opts.toolchain)
        env.update(overrides)
        cargo, extra = args[:args.index('--')], args[args.index('--') + 1:]
    elif not package and not manifest:
        package = (opts.function or '').split('::', 1)[0].replace('_', '-')
        if not re.fullmatch(r'[\w-]+', package) or '::' not in opts.function:
            raise ValueError('use package::module::item or select a build with --package/--manifest-path')
    if not opts.costgate:
        cargo = ['cargo', '+' + opts.toolchain, 'rustc', '--profile', opts.profile, *flags, *target]
        if package:
            cargo += ['-p', package]
        if manifest:
            cargo += ['--manifest-path', str(root / manifest)]
        if opts.features:
            cargo += ['--features', opts.features]
        if opts.no_default_features:
            cargo += ['--no-default-features']
    if opts.target:
        cargo += ['--target', opts.target]
    compiler = command(['rustc', '+' + opts.toolchain, '-vV'], root, stdout=subprocess.PIPE).stdout
    key = hashlib.sha256(compiler + repr((cargo, extra, env.get('RUSTFLAGS'), env.get('CARGO_ENCODED_RUSTFLAGS'), SCHEMA)).encode()).hexdigest()[:20]
    target_dir = cache / key
    receipts = target_dir / 'receipts'
    receipts.mkdir(parents=True, exist_ok=True)
    # Cargo fingerprints the compiler wrapper's name, not the diagnostic logic.
    wrapper = target_dir / 'rustc-capture'
    if not wrapper.is_symlink():
        wrapper.symlink_to(Path(__file__).resolve())
    env.update(RUSTC_WRAPPER=str(wrapper), **{WRAPPER: json.dumps(dict(roots=list(map(str, roots)), receipts=str(receipts)))})
    with tempfile.TemporaryFile() as errors:
        proc = subprocess.run(cargo + ['--target-dir', str(target_dir), '--message-format=json-render-diagnostics']
                              + (['--', *extra] if extra else []), cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=errors)
        if proc.returncode:
            errors.seek(0)
            sys.stderr.buffer.write(errors.read())
            raise ValueError(f'Cargo build failed ({proc.returncode})')
    result = []
    seen = set()
    for line in proc.stdout.splitlines():
        if not line.startswith(b'{'):
            continue
        msg = json.loads(line)
        if msg['reason'] != 'compiler-artifact':
            continue
        target = msg['target']
        manifest = Path(msg['manifest_path']).parent.resolve()
        index = receipts / artifact_key(manifest, target['name'].replace('-', '_'), ','.join(target['crate_types']))
        if index.is_file() and index not in seen:
            seen.add(index)
            result.extend(Module(Path(path), index.with_suffix('.remarks'), entries, root)
                          for path, entries in json.loads(index.read_text()).items())
    if not result:
        raise ValueError('no optimized artifacts captured (check the selected target)')
    return result


def strip_generics(name):
    depth, result = 0, []
    for ch in name:
        if ch == '<':
            depth += 1
        elif ch == '>' and depth:
            depth -= 1
        elif not depth:
            result.append(ch)
    return ''.join(result).replace('::::', '::').removesuffix('::')


def name_key(name):
    name = HASH.sub('', name.strip())
    if name.startswith('<'):
        depth = 0
        for i, ch in enumerate(name):
            depth += (ch == '<') - (ch == '>')
            if not depth:
                if name[i + 1:].startswith('::'):
                    name = name[1:i].split(' as ', 1)[0] + name[i + 1:]
                break
    return name.replace('::<', '<')


def query_key(name):
    first, sep, rest = name.partition('::')
    return first.replace('-', '_') + sep + rest


@dataclass
class Function:
    module: 'Module'
    name: str
    symbol: str
    offset: int

    @cached_property
    def ir(self):
        with self.module.path.open('rb') as file:
            file.seek(self.offset)
            lines = []
            for line in file:
                lines.append(line.decode().rstrip())
                if line.rstrip() == b'}':
                    return lines
        raise ValueError(f'incomplete LLVM body: {self.name}')

    @cached_property
    def asm(self):
        path = self.module.path.with_suffix('.s')
        with path.open('rb') as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as data:
            match = re.search(rb'^_?' + re.escape(self.symbol.encode()) + rb':[^\n]*\n', data, re.M)
            if not match:
                return []
            end = ASM_END.search(data, match.end())
            body = data[match.end():end.start()] if end else b''
            return body.decode().splitlines()

    @cached_property
    def subprogram(self):
        header = next(line for line in self.ir if line.startswith('define '))
        match = re.search(r'!dbg !(\d+)', header)
        return match[1] if match else ''

    @cached_property
    def layout(self):
        module, sub = self.module, self.subprogram
        name = module.attr(sub, 'name')
        if name.startswith('{async_fn#'):
            # rustc gives the poll routine and the corresponding environment the
            # same scope and concrete type arguments.
            namespace = module.namespace(module.attr(sub, 'scope'))
            rows = list(module.layouts(namespace, name.replace('{async_fn#', '{async_fn_env#', 1)))
        else:
            ty = module.attr(module.attr(sub, 'type'), 'types')
            ret = re.match(r'!\{!(\d+)', module.meta.get(ty, ''))
            rows = [module.layout(ret[1])] if ret and module.attr(ret[1], 'name').startswith('{async_fn_env#') else []
        return rows[0] if len(rows) == 1 else None

    @cached_property
    def remarks(self):
        found = []
        with self.module.remarks.open() as lines:
            for line in lines:
                if self.symbol not in line or not (m := MISS.match(line.strip())):
                    continue
                if m[3] == self.symbol:
                    found.append((self.module.file(m[1]), m[2], m[4]))
        return list(dict.fromkeys(found))

    @cached_property
    def sites(self):
        result = []
        call_name = ''
        for i, line in enumerate(self.ir):
            if m := re.match(r'; (?:call|invoke) (.*)', line):
                call_name = m[1]
                continue
            cost = classify(line, call_name)
            call_name = ''
            if cost:
                span = line
                if i + 1 < len(self.ir) and self.ir[i + 1].lstrip().startswith('to label '):
                    span += self.ir[i + 1]
                dbg = re.search(r'!dbg !(\d+)', span)
                result.append((i, cost, self.module.chain(dbg[1]) if dbg else (), line))
        return result


class Module:
    def __init__(self, path, remarks, entries, root):
        self.path, self.remarks, self.root = path, remarks, root
        self.functions = [Function(self, *item) for item in entries]

    def file(self, path):
        path = os.path.normpath(path).removeprefix(str(self.root) + '/')
        path = re.sub(r'^.*?/rustlib/src/rust/library/|^/rustc/[^/]+/library/', 'rust/', path)
        return re.sub(r'^.*?/registry/src/[^/]+/', 'registry/', path)

    @cached_property
    def meta(self):
        with self.path.open('rb') as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as data:
            start = data.find(b'\n!0 = ')
            if start == -1:
                return {}
            return {m[1].decode(): m[2].decode() for m in META.finditer(data, start + 1)}

    def attr(self, node, field):
        match = re.search(r'(?:\(|, )' + field + r': (?:"((?:\\.|[^"\\])*)"|!?([-\w]+))', self.meta.get(node, ''))
        return (match[1] if match[1] is not None else match[2]) if match else ''

    def filename(self, ident):
        d, f = (self.attr(ident, key) for key in ('directory', 'filename'))
        return self.file(str(Path(d) / f)) if f else '?'

    def chain(self, ident):
        result = []
        while ident:
            row = self.attr(ident, 'line')
            scope = self.attr(ident, 'scope')
            file = sub = ''
            while scope:
                file = file or self.attr(scope, 'file')
                if '!DISubprogram(' in self.meta.get(scope, ''):
                    sub = self.attr(scope, 'name')
                    owner = self.attr(self.attr(scope, 'scope'), 'name')
                    if owner.startswith(('Arc<', 'Box<')):
                        sub = owner.split('<', 1)[0] + '::' + sub
                    break
                scope = self.attr(scope, 'scope')
            result.append((self.filename(file), int(row or 0), sub))
            ident = self.attr(ident, 'inlinedAt')
        return tuple(result)

    def members(self, node):
        return re.findall(r'!(\d+)', self.meta.get(self.attr(node, 'elements'), ''))

    def namespace(self, node):
        result = []
        while node:
            result.append(self.attr(node, 'name'))
            node = self.attr(node, 'scope')
        return '::'.join(reversed(result))

    def layouts(self, namespace, env_name=None):
        for node, desc in self.meta.items():
            if desc.startswith('!DICompositeType(') and 'name: "{async_fn_env#' in desc:
                if env_name and self.attr(node, 'name') != env_name:
                    continue
                if self.namespace(self.attr(node, 'scope')) == namespace:
                    yield self.layout(node)

    def layout(self, node):
        # Rust's DWARF describes variants and the await location, not a live-memory trace.
        size = int(self.attr(node, 'size') or 0) // 8
        details = []
        for variant in self.members(node):
            for member in self.members(variant):
                state = self.attr(member, 'baseType')
                state_name = self.attr(state, 'name')
                if not state_name.startswith('Suspend'):
                    continue
                loc = f"{self.filename(self.attr(member, 'file'))}:{self.attr(member, 'line') or '?'}"
                fields = [(int(self.attr(f, 'size') or 0) // 8, self.attr(f, 'name'), int(self.attr(f, 'offset') or 0) // 8)
                          for f in self.members(state)]
                fields = sorted((x for x in fields if x[0]), reverse=True)
                if fields:
                    end = max(n + offset for n, _, offset in fields)
                    details.append((fields[0][0], f'{state_name} {loc} (fields end at {end} B): ' + ', '.join(f'{n} {s} B' for s, n, _ in fields[:4])))
        return self.attr(node, 'name'), size, tuple(line for _, line in sorted(details, reverse=True))


def classify(line, call_name):
    if re.search(r'\b(atomicrmw|cmpxchg|fence|load atomic|store atomic)\b', line):
        op = re.search(r'\b(atomicrmw \w+|cmpxchg|fence|load atomic|store atomic)\b', line)[0]
        order = ' '.join(re.findall(r'\b(?:monotonic|acquire|release|acq_rel|seq_cst|unordered)\b', line.split(', !', 1)[0]))
        return 'atomic', f'{op} {order}'.rstrip()
    if not (call := re.search(r'\b(?:call|invoke)\b [^@%\n]*?([@%])"?(' + SYMBOL + r')"?\(', line)):
        return None
    target = HASH.sub('', call_name or call[2])
    if call[1] == '%':
        return 'indirect/dyn?', 'indirect call'
    if target.startswith(('llvm.memcpy', 'llvm.memmove')) or target in ('memcpy', 'memmove'):
        length = re.search(r', i\d+ (?:noundef )?(\d+)(?:,|\))', line)
        if not length or int(length[1]) >= 64:
            return 'copy', target.split('.')[1] + (f' {length[1]} B' if length else ' (size unknown)') if target.startswith('llvm.') else target
    if target.startswith('llvm.'):
        return None
    if re.search(r'(?:^|::)_{0,2}(?:rust_|rdl_|rgl_)?(?:alloc|alloc_zeroed|realloc|malloc|calloc|aligned_alloc)$', target):
        length = re.search(r'\(i\d+ (?:noundef )?(\d+)', line)
        return 'alloc', target + (f' {length[1]} B' if length else '')
    if re.search(r'(?:^|::)(?:panic(?:$|_(?!count::))|unwrap_failed|rust_begin_unwind|assert_failed|begin_panic|unreachable_default_msg)', target):
        return 'panic edge', target
    if re.search(r'(?:Mutex|RwLock|pthread_mutex|pthread_rwlock).*?(?:lock|read|write|wait)(?:_contended)?$', target):
        return 'lock', target
    return 'call', target


def resolve(modules, query):
    query = query_key(query)
    entries = [f for module in modules for f in module.functions]
    raw = query[1:] if query.startswith(('__R', '__ZN')) else query
    exact = [f for f in entries if HASH.sub('', f.name) == query or f.symbol == raw]
    if not exact:
        key = name_key(query)
        exact = [f for f in entries if name_key(f.name) == key]
        if not exact and '<' not in key:
            exact = [f for f in entries if strip_generics(name_key(f.name)) == key]
        if not exact:
            exact = [f for f in entries if name_key(f.name).endswith('::{closure#0}')
                     and key in (name_key(f.name).removesuffix('::{closure#0}'),
                                 strip_generics(name_key(f.name)).removesuffix('::{closure#0}'))
                     and f.module.attr(f.subprogram, 'name').startswith('{async_fn#')]
    if len(exact) > 1:
        matches = '\n'.join(f'  {f.name} [{f.module.path.name}]' for f in exact[:8])
        raise ValueError(f'ambiguous: {query} ({len(exact)} matches)\n{matches}')
    return exact[0] if exact else None


def place(chain):
    return ' <- '.join(f'{path}:{line or "?"}' for path, line, _ in chain) or 'location unavailable'


def short_name(name):
    return name if len(name) <= 72 else strip_generics(name_key(name))[:69] + '…'


def asm_lines(func):
    return [s.strip() for s in func.asm if s.startswith('\t') and not s.lstrip().startswith(('.', '#', ';', '//'))]


def source(func):
    counts = Counter(kind for _, (kind, _), _, _ in func.sites)
    width = len(asm_lines(func))
    size = f'{width} asm instructions' if width else 'asm size unavailable'
    calls = sum(kind != 'atomic' and (kind != 'copy' or '@llvm.' not in line) for _, (kind, _), _, line in func.sites)
    header = f'{size}; calls left (IR): {calls}; ' + '; '.join(f'{counts[k]} {k}' for k in ('alloc', 'atomic', 'lock', 'panic edge', 'copy', 'indirect/dyn?'))
    events = []
    for _, (kind, value), chain, line in func.sites:
        if kind == 'atomic' and value.startswith('atomicrmw add ') and any(
                sub.startswith(('Arc::clone', 'clone<')) and path.endswith(('alloc/src/sync.rs', 'alloc/src/rcs/arc.rs'))
                for path, _, sub in chain):
            value += ' (Arc::clone)'
        if kind == 'alloc' and any(sub.startswith('Box::') or path.endswith(('alloc/src/boxed.rs', 'alloc/src/boxed/mod.rs'))
                                   for path, _, sub in chain):
            value += ' (Box)'
        reason = ''
        if kind != 'atomic' and (callee := re.search(r'@"?(' + SYMBOL + r')"?\(', line)):
            sites = {f'{path}:{row}' for path, row, _ in chain}
            reasons = sorted({why for pos, sym, why in func.remarks if sym == callee[1] and pos.rsplit(':', 1)[0] in sites})
            if len(reasons) == 1:
                reason = f' [not inlined: {reasons[0]}]'
        label = f'{kind}: {short_name(value)}{reason}'
        events.append(((kind, value, tuple((path, sub) for path, _, sub in chain), reason),
                       f'{label} @ {place(chain)}'))
    # Show one of each cost before a large group (usually atomic loads) fills the screen.
    first, rest, seen = [], [], set()
    for event in sorted(events, key=lambda item: item[0][0] == 'call'):
        kind = event[0][0]
        (rest if kind in seen else first).append(event)
        seen.add(kind)
    return header, first + rest


def normalize_ir(func):
    values, globals_ = {}, {}
    result = []
    call_name = ''
    for line in func.ir:
        if line.startswith('; '):
            if match := re.match(r'; (?:call|invoke) (.*)', line):
                call_name = HASH.sub('', match[1])
            continue
        line = re.split(r'(?:,)? !\w+ !\d+|\s+; ', line, maxsplit=1)[0]
        line = re.sub(r' #\d+', '', line)
        if not line or line.lstrip().startswith('#dbg_') or '@llvm.experimental.noalias.scope.decl(' in line:
            continue
        if line.startswith('define '):
            line = line.replace(func.symbol, '<function>')
        if call_name and re.search(r'\b(?:call|invoke)\b', line):
            line = re.sub(r'@"?' + SYMBOL + r'"?(?=\()', lambda _: '@' + call_name, line, count=1)
        call_name = ''
        if re.fullmatch(SYMBOL + ':', line):
            line = '%' + line[:-1] + ':'
        # Rename both label definitions and SSA uses, while keeping immediates.
        line = re.sub('%(' + SYMBOL + ')', lambda m: f'%v{values.setdefault(m[1], len(values))}', line)
        line = re.sub(r'@(?:alloc_[0-9a-f]+|\.L[^ ,)\]]+|_+R[NICXMSY]\w+)(?:\.\d+)?',
                      lambda m: f'@anon{globals_.setdefault(m[0], len(globals_))}', line)
        result.append(line)
    return result


REG = re.compile(r'(?<![\w.@$])(?:%[a-z][a-z0-9]+|(?:[xwbsdqvh]|z|p)\d+)(?!\w)')
ABI = {f'{width}{n}': f'{width}arg{n}' for width in 'xwvdsq' for n in range(8)} | {
    '%' + reg: role for reg, role in zip(('rdi', 'rsi', 'rdx', 'rcx', 'r8', 'r9', 'rax', 'rsp', 'rip'),
                                       ('arg0', 'arg1', 'arg2', 'arg3', 'arg4', 'arg5', 'ret', 'sp', 'pc'))}
ASM_LABEL = re.compile(r'(?<!\w)\.?L(?:BB|CPI|JTI|tmp|loh|func_begin|func_end)[\w.]+')


def normalize_asm(func):
    regs, labels = {}, {}
    known = {f.symbol: HASH.sub('', f.name) for f in func.module.functions}
    for line in func.ir:
        if m := re.match(r'; (?:call|invoke) (.*)', line):
            target = m[1]
        elif m := re.search(r'@"?(' + SYMBOL + r')"?\(', line):
            if target:
                known[m[1]] = HASH.sub('', target)
            target = ''
        else:
            target = ''
    result = []
    for line in func.asm:
        line = re.split(r'\s(?:;|//|# )', line.strip(), maxsplit=1)[0]
        if not line or line.startswith((';', '#', '//')) or line.startswith('.') and not line.endswith(':'):
            continue
        if line.endswith(':') and not ASM_LABEL.match(line):
            continue
        line = ASM_LABEL.sub(lambda m: f'L{labels.setdefault(m[0], len(labels))}', line)
        # Preserve register classes/width and equality, not physical register numbers.
        line = REG.sub(lambda m: ABI[m[0]] if m[0] in ABI else f'{m[0][0]}r{regs.setdefault(m[0], len(regs))}', line)
        line = re.sub(r'_?(_R\w+|_ZN\w+)(?:\.\w+)*',
                      lambda m: known.get(m[1], f'sym{labels.setdefault(m[0], len(labels))}'), line)
        result.append(' '.join(line.split()))
    return result


def mir_view(func):
    path = next(iter(func.module.path.parent.glob(func.module.path.name.split('.rcgu')[0] + '.mir')), None)
    if not path:
        candidates = list(func.module.path.parent.glob('*.mir'))
        if len(candidates) == 1:
            path = candidates[0]
    if not path:
        raise ValueError('not found: MIR file')
    # MIR prints impl spans instead of type names. Match the method and source file;
    # if that is not unique, report it rather than choose between impls.
    key = strip_generics(name_key(func.name))
    method = key.removesuffix('::{closure#0}').rsplit('::', 1)[-1]
    file = func.module.filename(func.module.attr(func.subprogram, 'file'))
    matches = []
    with path.open() as src:
        for line in src:
            if not line.startswith('fn ') or not (line.startswith(f'fn {method}(') or f'::{method}(' in line):
                continue
            if (impl := re.search(r'<impl at (.+?):\d+', line)) and func.module.file(impl[1]) != file:
                continue
            body = [line.rstrip()]
            for row in src:
                body.append(row.rstrip())
                if row == '}\n':
                    break
            matches.append(body)
    if len(matches) != 1:
        raise ValueError(f'{"ambiguous" if matches else "not found"}: MIR for {func.name}')
    return [func.module.file(line) for line in matches[0]]


def view(func, mode, diff):
    if mode == 'asm':
        if not func.asm:
            raise ValueError(f'not found: assembly for {func.name}')
        return normalize_asm(func) if diff else func.asm
    if mode == 'mir':
        lines = mir_view(func)
        return [re.sub(r'\.rs:\d+:\d+', '.rs:LINE', line) for line in lines] if diff else lines
    if mode == 'remarks':
        targets = {re.search(r'@"?(' + SYMBOL + r')"?\(', line)[1]: value
                   for _, (kind, value), _, line in func.sites if kind != 'atomic'
                   and re.search(r'@"?(' + SYMBOL + r')"?\(', line)}
        return sorted({f'{targets.get(sym, "callee no longer present")}: {reason}' + ('' if diff else f' @ {pos}')
                       for pos, sym, reason in func.remarks})
    if diff:
        return normalize_ir(func)
    locations = {i: place(chain) for i, _, chain, _ in func.sites}
    return [s + (f' ; {locations[i]}' if i in locations else '') for i, s in enumerate(func.ir)]


def screen(lines):
    columns, rows = shutil.get_terminal_size((100, 24))
    if not sys.stdout.isatty():
        if len(lines) > SOURCE_LIMIT:
            lines = lines[:SOURCE_LIMIT - 1] + [f'… {len(lines) - SOURCE_LIMIT + 1} more; use --view ir']
        print('\n'.join(lines))
        return
    remaining = max(2, rows - 2)
    for i, line in enumerate(lines):
        wrapped = textwrap.wrap(line, width=max(20, columns), subsequent_indent='  ')
        if len(wrapped) >= remaining:
            print(f'… {len(lines) - i} more; use --view ir')
            return
        print('\n'.join(wrapped))
        remaining -= len(wrapped)


def changes(before, after):
    # Compare multisets so reordered instructions and shifted file:line numbers
    # do not manufacture new cost sites. Display locations from their own revision.
    by_key = defaultdict(deque)
    for key, line in before:
        by_key[key].append(line)
    added = []
    for key, line in after:
        if by_key[key]:
            by_key[key].popleft()
        else:
            added.append('+ ' + line)
    return [*('- ' + line for lines in by_key.values() for line in lines), *added]


def layout_report(modules, query):
    """An async constructor can be entirely inlined but still have layout metadata."""
    namespace, sep, env = query_key(query).partition('::{async_fn_env#')
    rows = list(dict.fromkeys(row for module in modules for row in module.layouts(namespace, '{async_fn_env#' + env if sep else None)))
    if len(rows) > 1:
        raise ValueError(f'ambiguous: {query} has {len(rows)} concrete future layouts; narrow the build target')
    if rows:
        name, size, details = rows[0]
        return [f'future {size} B {name} (no standalone constructor body)', *details]
    return []


def compare(old_modules, new_modules, opts):
    old = resolve(old_modules, opts.function) if old_modules else None
    new = resolve(new_modules, old.name if old and opts.function.startswith(('_R', '__R', '_ZN', '__ZN')) else opts.function)
    if not old and old_modules and new:
        old = resolve(old_modules, new.name)
    if not old and not new:
        if opts.view == 'source':
            after = layout_report(new_modules, opts.function)
            if after:
                if not old_modules:
                    screen([opts.function, *after])
                else:
                    before = layout_report(old_modules, opts.function)
                    screen(list(unified_diff(before, after, n=0, lineterm='')) or ['no changes'])
                return
        raise ValueError(f'not found: {opts.function} (not emitted for this build; select its workload target)')
    if opts.view == 'source':
        after, events = source(new) if new else ('not found', [])
        if not old_modules:
            layout = [f'future {new.layout[1]} B', *new.layout[2][:2]] if new.layout else []
            screen([new.name, after, *layout, *(event for _, event in events)])
        else:
            before, old_events = source(old) if old else ('not found', [])
            delta = [f'- {before}', f'+ {after}'] if before != after else []
            old_layout = old.layout if old else None
            new_layout = new.layout if new else None
            if (old_layout and old_layout[1]) != (new_layout and new_layout[1]):
                delta += [f'{sign} future {item[1]} B' for sign, item in (('-', old_layout), ('+', new_layout)) if item]
            screen(delta + changes(old_events, events) or ['no cost-site changes (use --view ir for code changes)'])
    elif old_modules:
        delta = list(unified_diff(view(old, opts.view, True) if old else [], view(new, opts.view, True) if new else [],
                                  fromfile=opts.against, tofile='working tree', n=0, lineterm=''))
        print('\n'.join(delta or ['no changes']))
    else:
        print('\n'.join(view(new, opts.view, False) or ['no missed-inline remarks']))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('function', nargs='?', help='package::module::item or an exact emitted symbol')
    p.add_argument('--against', metavar='REV')
    p.add_argument('--view', choices=['source', 'asm', 'ir', 'mir', 'remarks'], default='source')
    p.add_argument('--list', action='store_true', help='list emitted names (with --against, added and removed names)')
    p.add_argument('--manifest-path', type=Path)
    p.add_argument('--package', '-p')
    targets = p.add_mutually_exclusive_group()
    targets.add_argument('--bin')
    targets.add_argument('--example')
    targets.add_argument('--test')
    p.add_argument('--features')
    p.add_argument('--no-default-features', action='store_true')
    p.add_argument('--target')
    p.add_argument('--profile', default='release')
    p.add_argument('--toolchain')
    harness = p.add_mutually_exclusive_group()
    harness.add_argument('--same-code', action='store_true', help='use the same-code release harness')
    harness.add_argument('--costgate', action='store_true', help='use the measured costgate release build (Linux)')
    opts = p.parse_args()
    if not opts.function and not opts.list:
        p.error('supply FUNCTION or --list')
    if opts.costgate and sys.platform != 'linux':
        p.error('--costgate needs Linux; choose a native Cargo target instead')
    if (opts.costgate or opts.same_code) and (opts.manifest_path or opts.package or opts.bin or opts.example or opts.test
                                             or opts.features or opts.no_default_features or opts.profile != 'release'):
        p.error('a measured harness fixes the Cargo target, features and profile')
    if opts.manifest_path and (opts.manifest_path.is_absolute() or '..' in opts.manifest_path.parts):
        p.error('--manifest-path must be relative to the repository')
    if not opts.toolchain:
        opts.toolchain = runpy.run_path(str(ROOT / 'perf/costgate.py'))['RUST'] if opts.costgate else 'stable'
    cache = ROOT / 'target/ir-debug'
    before = []
    if opts.against:
        base = git('rev-parse', '--verify', '--end-of-options', f'{opts.against}^{{commit}}')
        before = build(snapshot(base, cache), cache / base, opts)
    after = build(ROOT, cache / 'working', opts)
    if opts.list:
        names = lambda group: {f.name for m in group for f in m.functions if not opts.function or opts.function in f.name}
        if before:
            print('\n'.join([*('- ' + f for f in sorted(names(before) - names(after))),
                             *('+ ' + f for f in sorted(names(after) - names(before)))] or ['no emitted name changes']))
        else:
            print('\n'.join(sorted(names(after))))
    else:
        compare(before, after, opts)
    return 0


if __name__ == '__main__':
    try:
        sys.exit(capture() if WRAPPER in os.environ else main())
    except BrokenPipeError:
        sys.stdout = open(os.devnull, 'w')
        sys.exit(0)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f'ir-debug: {error}', file=sys.stderr)
        sys.exit(1)