#!/usr/bin/env python3
"""Explain static costs in a Cargo release build, without installing a profiler."""
import argparse
from bisect import bisect_right
from collections import Counter, defaultdict, deque
from dataclasses import dataclass
from difflib import get_close_matches, unified_diff
from functools import cached_property
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import runpy
import shlex
import subprocess
import sys
import tempfile
import tomllib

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
COSTS = ('alloc', 'atomic', 'lock', 'panic edge', 'copy', 'indirect/dyn?')
DIRECT = re.compile(r'\b(?:call|invoke|callbr)\b [^@%\n]*?([@%])"?(' + SYMBOL + r')"?\(')
DBG = re.compile(r'!dbg !(\d+)')
RANGE = re.compile(r'^(.+?):(\d+)(?::(\d+))?(?:-(\d+)(?::(\d+))?)?$')


class NotFound(ValueError):
    pass


class Ambiguous(ValueError):
    def __init__(self, message, matches=()):
        super().__init__(message)
        self.matches = matches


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
    macro = ['-Ccollapse-macro-debuginfo=yes'] if config.get('macro_calls') else []
    with receipt.with_suffix('.remarks').open('w') as remarks:
        with subprocess.Popen([rustc, *args, '-Cdebuginfo=2', '-Cremark=inline', *macro], stderr=subprocess.PIPE) as proc:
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
    key = hashlib.sha256(compiler + repr((cargo, extra, env.get('RUSTFLAGS'), env.get('CARGO_ENCODED_RUSTFLAGS'), SCHEMA)).encode()
                         + (b'macro-calls' if opts.macro_call_sites else b'')).hexdigest()[:20]
    target_dir = cache / key
    receipts = target_dir / 'receipts'
    receipts.mkdir(parents=True, exist_ok=True)
    # Cargo fingerprints the compiler wrapper's name, not the diagnostic logic.
    wrapper = target_dir / 'rustc-capture'
    if not wrapper.is_symlink():
        wrapper.symlink_to(Path(__file__).resolve())
    env.update(RUSTC_WRAPPER=str(wrapper), **{WRAPPER: json.dumps(dict(roots=list(map(str, roots)), receipts=str(receipts),
                                                         macro_calls=opts.macro_call_sites))})
    with tempfile.TemporaryFile() as errors:
        proc = subprocess.run(cargo + ['--target-dir', str(target_dir), '--message-format=json-render-diagnostics']
                              + (['--', *extra] if extra else []), cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=errors)
        if proc.returncode:
            errors.seek(max(0, errors.tell() - 4096))
            diagnostics = errors.read().decode(errors='replace').strip().splitlines()
            raise ValueError(f'Cargo build failed ({proc.returncode}): ' + ' | '.join(diagnostics[-8:]))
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
        return self.module.future(self.subprogram)

    @cached_property
    def asm_size(self):
        return len(asm_lines(self)) or None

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

    def records(self):
        for i, line in enumerate(self.ir):
            if not re.match(r'^  [a-z%]', line) or line.lstrip().startswith(('to label ', 'cleanup', 'catch ', 'filter ')):
                continue
            end = i + 1
            while end < len(self.ir) and (self.ir[end].startswith('    ') or
                    self.ir[end].lstrip().startswith(('to label ', ']', 'cleanup', 'catch ', 'filter '))):
                end += 1
            span = '\n'.join(self.ir[i:end])
            dbg = DBG.search(span)
            name = re.match(r'\s*; (?:call|invoke|callbr) (.*)', self.ir[i - 1])
            yield i, span, dbg[1] if dbg else '', name[1] if name else ''

    @cached_property
    def sites(self):
        return [(i, cost, self.module.chain(dbg), span) for i, span, dbg, name in self.records()
                if (cost := classify(span.split('\n', 1)[0], name))]

    @cached_property
    def counts(self):
        return dict(Counter(kind for _, (kind, _), _, _ in self.sites))


class Module:
    def __init__(self, path, remarks, entries, root):
        self.path, self.remarks, self.root = path, remarks, root
        self.functions = [Function(self, *item) for item in entries]

    def file(self, path):
        path = os.path.normpath(path).removeprefix(str(self.root) + '/')
        path = re.sub(r'^.*?/rustlib/src/rust/library/|^/rustc/[^/]+/library/', 'rust/', path)
        return re.sub(r'^.*?/registry/src/[^/]+/', 'registry/', path)

    def hits(self, pattern):
        """Map matching bytes to a candidate body without loading all IR bodies."""
        if not self.functions:
            return
        offsets = [f.offset for f in self.functions]
        with self.path.open('rb') as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as data:
            end = data.find(b'\n!0 = ', offsets[-1])
            for match in pattern.finditer(data, offsets[0], end if end >= 0 else len(data)):
                yield self.functions[bisect_right(offsets, match.start()) - 1]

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

    @cached_property
    def frames(self):
        return {}

    def chain(self, ident):
        if not ident:
            return ()
        if ident not in self.frames:
            row = int(self.attr(ident, 'line') or 0)
            col = int(self.attr(ident, 'column') or 0)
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
            self.frames[ident] = ((self.filename(file), row, sub, col, scope),) + self.chain(self.attr(ident, 'inlinedAt'))
        return self.frames[ident]

    def members(self, node):
        return re.findall(r'!(\d+)', self.meta.get(self.attr(node, 'elements'), ''))

    def namespace(self, node):
        result = []
        while node:
            result.append(self.attr(node, 'name'))
            node = self.attr(node, 'scope')
        return '::'.join(reversed(result))

    def future(self, sub):
        name = self.attr(sub, 'name')
        if name.startswith(('{async_fn#', '{async_block#', '{async_closure#')):
            namespace = self.namespace(self.attr(sub, 'scope'))
            kind, num = name.split('#', 1)
            rows = list(self.layouts(namespace, kind + '_env#' + num))
        else:
            ty = self.attr(self.attr(sub, 'type'), 'types')
            ret = re.match(r'!\{!(\d+)', self.meta.get(ty, ''))
            rows = [self.layout(ret[1])] if ret and self.attr(ret[1], 'name').startswith('{async_fn_env#') else []
        return rows[0] if len(rows) == 1 else None

    def layouts(self, namespace, env_name=None):
        for node, desc in self.meta.items():
            if desc.startswith('!DICompositeType(') and re.search(r'name: "\{async_(?:fn|block|closure)_env#', desc):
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
                fields.sort(reverse=True)
                end = max((n + offset for n, _, offset in fields if n), default=0)
                details.append(dict(state=state_name, location=loc, extent_bytes=end,
                                    fields=[dict(name=n, bytes=b, offset=o) for b, n, o in fields]))
        return self.attr(node, 'name'), size, tuple(sorted(details, key=lambda d: (-d['extent_bytes'], d['state'])))


def classify(line, call_name):
    if re.search(r'\b(atomicrmw|cmpxchg|fence|load atomic|store atomic)\b', line):
        op = re.search(r'\b(atomicrmw \w+|cmpxchg|fence|load atomic|store atomic)\b', line)[0]
        order = ' '.join(re.findall(r'\b(?:monotonic|acquire|release|acq_rel|seq_cst|unordered)\b', line.split(', !', 1)[0]))
        return 'atomic', f'{op} {order}'.rstrip()
    if not (call := DIRECT.search(line)):
        return None
    target = HASH.sub('', call_name or call[2])
    if call[1] == '%':
        return 'indirect/dyn?', 'indirect call'
    if target.startswith(('llvm.memcpy', 'llvm.memmove')) or target in ('memcpy', 'memmove'):
        length = re.search(r', i\d+ (?:noundef )?(\d+)(?:,|\))', line)
        return 'copy', target.removeprefix('llvm.').split('.')[0] + (f' {length[1]} B' if length else ' (size unknown)')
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
    if not exact and '<' not in query:
        exact = [f for f in entries if strip_generics(name_key(f.name)).endswith('::' + query)]
    if len(exact) > 1:
        matches = [(f.name, f.symbol, f.asm_size if i < 11 else None)
                   for i, f in enumerate(sorted(exact, key=lambda f: (f.name, f.symbol)))]
        raise Ambiguous(f'ambiguous: {query} ({len(exact)} matches)', matches)
    return exact[0] if exact else None


def inline_facts(modules, query):
    """Locate optimized instructions whose inline chain contains an absent body."""
    key = name_key(query_key(query))
    for module in modules:
        scopes = set()
        for ident, record in module.meta.items():
            if '!DISubprogram(' not in record:
                continue
            name = name_key(module.namespace(ident).removeprefix('::'))
            if (name == key or ('<' not in key and strip_generics(name) == key)
                    or module.attr(ident, 'linkageName') == query):
                scopes.add(ident)
        if not scopes:
            continue
        sites = {ident for ident, record in module.meta.items() if '!DILocation(' in record
                 and any(frame[-1] in scopes for frame in module.chain(ident)[:-1])}
        if not sites:
            continue
        pattern = re.compile(rb'!dbg !(?:' + b'|'.join(k.encode() for k in sites) + rb')(?!\d)')
        bodies = {f.offset: f for f in module.hits(pattern)}
        for _, body in sorted(bodies.items()):
            for _, _, dbg, _ in body.records():
                if dbg in sites:
                    location = place(module.chain(dbg))
                    yield fact('inline body', 'release LLVM debug locations',
                               f'inlined into {short_name(body.name)} @ {location}',
                               name=body.name, symbol=body.symbol, location=location)
                    break


def place(chain):
    return ' <- '.join(f'{path}:{line or "?"}' + (f':{col}' if col else '') for path, line, _, col, _ in chain) or 'location unavailable'


def short_name(name):
    return name if len(name) <= 72 else name[:35] + '…' + name[-36:]


def asm_lines(func):
    return [s.strip() for s in func.asm if s.startswith('\t') and not s.lstrip().startswith(('.', '#', ';', '//'))]


def source(func):
    counts = Counter(func.counts)
    width = func.asm_size
    size = f'{width} asm instructions' if width else 'asm size unavailable'
    calls = sum(kind != 'atomic' and (kind != 'copy' or '@llvm.' not in line) for _, (kind, _), _, line in func.sites)
    header = f'{size}; calls left (IR): {calls}; ' + '; '.join(f'{counts[k]} {k}' for k in ('alloc', 'atomic', 'lock', 'panic edge', 'copy', 'indirect/dyn?'))
    events = []
    for _, (kind, value), chain, line in func.sites:
        if kind == 'atomic' and value.startswith('atomicrmw add ') and any(
                sub.startswith(('Arc::clone', 'clone<')) and path.endswith(('alloc/src/sync.rs', 'alloc/src/rcs/arc.rs'))
                for path, _, sub, _, _ in chain):
            value += ' (Arc::clone)'
        if kind == 'alloc' and any(sub.startswith('Box::') or path.endswith(('alloc/src/boxed.rs', 'alloc/src/boxed/mod.rs'))
                                   for path, _, sub, _, _ in chain):
            value += ' (Box)'
        reason = ''
        if kind != 'atomic' and (callee := re.search(r'@"?(' + SYMBOL + r')"?\(', line)):
            points = {f'{path}:{row}:{col}' for path, row, _, col, _ in chain if col}
            lines = {f'{path}:{row}' for path, row, _, col, _ in chain if not col}
            reasons = sorted({why for pos, sym, why in func.remarks if sym == callee[1] and
                              (pos in points or pos.rsplit(':', 1)[0] in lines)})
            if len(reasons) == 1:
                reason = f' [not inlined: {reasons[0]}]'
        label = f'{kind}: {short_name(value)}{reason}'
        events.append(((kind, value, tuple((path, sub) for path, _, sub, _, _ in chain), reason),
                       f'{label} @ {place(chain)}'))
    # Show one of each cost before a large group (usually atomic loads) fills the screen.
    first, rest, seen = [], [], set()
    for event in sorted(events, key=lambda item: (item[0][0] == 'call', 'Arc::clone' not in item[0][1])):
        kind = event[0][0]
        (rest if kind in seen else first).append(event)
        seen.add(kind)
    return header, first + rest


def state_text(state):
    fields = state['fields']
    names = ', '.join(f"{f['name']} {f['bytes']} B" for f in fields[:4])
    extra = f' (+{len(fields) - 4} fields)' if len(fields) > 4 else ''
    return f"{state['state']} {state['location']} (fields end at {state['extent_bytes']} B): {names or 'no stored fields'}{extra}"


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
        raise NotFound('not found: MIR file')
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
        raise (Ambiguous if matches else NotFound)(f'{"ambiguous" if matches else "not found"}: MIR for {func.name}')
    return [func.module.file(line) for line in matches[0]]


def view(func, mode, diff):
    if mode == 'asm':
        if not func.asm:
            raise NotFound(f'not found: assembly for {func.name}')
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
    rows = list({json.dumps(row): row for module in modules
                 for row in module.layouts(namespace, '{async_fn_env#' + env if sep else None)}.values())
    if len(rows) > 1:
        raise Ambiguous(f'ambiguous: {query} has {len(rows)} concrete future layouts; narrow the build target')
    if rows:
        name, size, details = rows[0]
        return [f'future {size} B {name} (no standalone constructor body)', *map(state_text, details)]
    return []


def fact(kind, source, text, **data):
    return dict(kind=kind, source=source, text=text, data=data)


def layouts_facts(layout, *, exact=None):
    name, size, states = layout
    return [fact('future', 'LLVM debug types', f'future {size} B', name=name, bytes=size),
            *(fact('state', 'LLVM debug types', state_text(s), await_line_match=exact, **s) for s in states)]


def body_fact(func, head):
    return fact('body', 'release LLVM IR / asm', head, name=func.name, symbol=func.symbol,
                asm_instructions=func.asm_size, counts=func.counts)


def callees(func):
    return Counter((m[2], HASH.sub('', name or m[2])) for _, ir, _, name in func.records()
                   if (m := DIRECT.search(ir.split('\n', 1)[0])) and m[1] == '@' and not m[2].startswith('llvm.'))


def callers(modules, func):
    pattern = re.compile(rb'@"?' + re.escape(func.symbol.encode()) + rb'"?\(')
    for module in modules:
        candidates = {peer.offset: peer for peer in module.hits(pattern)}
        for peer in candidates.values():
            count = sum(n for (symbol, _), n in callees(peer).items() if symbol == func.symbol)
            if count:
                yield peer.name, peer.symbol, count


def name_refs(func):
    name = strip_generics(name_key(func.name)).removesuffix('::{closure#0}')
    leaf = name.rsplit('::', 1)[-1]
    key = '::'.join(name.split('::')[-2:])
    return leaf, key


def repository_facts(func):
    leaf, key = name_refs(func)
    decisions = ROOT / 'docs/decisions.md'
    if decisions.is_file():
        for i, line in enumerate(decisions.read_text().splitlines(), 1):
            if re.match(r'^\| \d{4} \|', line) and (key in line or f'`{leaf}`' in line):
                yield fact('decision', f'docs/decisions.md:{i}', 'decision ' + line.split(' | ')[0][2:] + ': ' + line.split(' | ')[2], row=line)
    if re.fullmatch(r'[a-zA-Z_]\w*', leaf):
        proc = subprocess.run(['git', 'grep', '-n', '-I', '-w', '-F', '-e', leaf, '--', 'proofs/', ':(glob)**/proofs/**'],
                              cwd=ROOT, text=True, capture_output=True)
        for line in sorted(proc.stdout.splitlines()):
            path, row, text = line.split(':', 2)
            yield fact('proof mention', f'{path}:{row}', f'proof name hit: {Path(path).name}:{row}', match=text.strip())
    module, sub = func.module, func.subprogram
    path = module.filename(module.attr(sub, 'file'))
    start = int(module.attr(sub, 'line') or 0)
    if start and (ROOT / path).is_file() and not Path(path).is_absolute():
        own = {row for _, _, dbg, _ in func.records() for f, row, _, _, scope in module.chain(dbg)
               if f == path and scope == sub and row >= start}
        end = min(max(own, default=start), len((ROOT / path).read_text().splitlines()))
        if end < start:
            return
        proc = subprocess.run(['git', 'blame', '--line-porcelain', '-L', f'{start},{end}', '--', path],
                              cwd=ROOT, text=True, capture_output=True)
        commits = set()
        for sha, stamp, title in re.findall(r'^([0-9a-f]{40,64}) [^\n]+\n(?:(?!summary ).*\n)*?^committer-time (\d+)\n[^\n]*\n^summary (.*)$', proc.stdout, re.M):
            if sha.strip('0'):
                commits.add((int(stamp), sha, title))
        for _, sha, title in sorted(commits, reverse=True):
            yield fact('commit', f'git blame {path}:{start}-{end}', f'{sha[:8]} {title}', sha=sha, subject=title)


def measured_facts(func, capture):
    name = HASH.sub('', func.name)
    ledger = ROOT / 'perf/baseline/costgate-functions.json'
    if ledger.is_file():
        for cell, table in sorted(json.loads(ledger.read_text()).items()):
            hits = [n for sym, n in table.items() if HASH.sub('', sym) == name]
            if len(hits) == 1:
                yield fact('count', 'perf/baseline/costgate-functions.json', f'{cell}: {hits[0]}/16 ops',
                           cell=cell, value=hits[0], operations=16)
    if capture:
        for mode in sorted({r[1] for r in capture['rows']}):
            rows = [r for r in capture['rows'] if r[1] == mode]
            total = sum(r[5] for r in rows)
            samples = sum(r[4] for r in rows)
            unresolved = [r for r in rows if not r[2] or not r[2][0]]
            if not total or not samples or capture['lost'] or max(sum(r[5] for r in unresolved) / total,
                                                                 sum(r[4] for r in unresolved) / samples) > .05:
                continue
            hits = [r[5] for r in rows if r[2] and (HASH.sub('', r[2][0]) == name or r[2][0] == func.symbol)]
            if hits:
                weight, unit = sum(hits), capture['settings'][5]
                yield fact('profile', capture['source'], f'{weight / total:.2%} {mode} self ({unit}; {capture["workload"][0]})',
                           mode=mode, unit=unit, weight=weight, total=total, samples=samples,
                           workload=capture['workload'], sha256=capture['sha256'])


def symbol_facts(modules, func, capture):
    head, sites = source(func)
    yield body_fact(func, head)
    if func.layout:
        yield from layouts_facts(func.layout)
    sample = [fact('site', 'release LLVM IR / inline remarks', text, cost=key[0], detail=key[1],
                   reason=key[3] or None, location=text.rpartition(' @ ')[2]) for key, text in sites]
    graph = []
    for direction, entries in (('callers', sorted(callers(modules, func))),
                               ('callees', sorted((name, sym, n) for (sym, name), n in callees(func).items()))):
        for name, symbol, n in entries:
            graph.append(fact(direction, 'release LLVM IR', f'{direction}: {n}× {short_name(name)}',
                              name=name, symbol=symbol, count=n))
    key = strip_generics(name_key(func.name))
    instances = sorted({(f.name, f.symbol): f for m in modules for f in m.functions if
                        strip_generics(name_key(f.name)) == key and f.symbol != func.symbol}.items())
    generic = [fact('instance', 'release asm', f'{short_name(name)}: {f.asm_size or "?"} asm insns',
                    name=name, symbol=sym, asm_instructions=f.asm_size) for (name, sym), f in instances]
    repo = list(repository_facts(func))
    recorded = list(measured_facts(func, capture))
    # A large class of sites must not hide every other kind of evidence.
    groups = [deque(row for row in sample if row['data']['cost'] != 'call'), deque(row for row in graph if row['kind'] == 'callers'),
              deque(row for row in graph if row['kind'] == 'callees'), deque(generic),
              deque(recorded), *(deque(row for row in repo if row['kind'] == kind)
                                for kind in ('decision', 'proof mention', 'commit')),
              deque(row for row in sample if row['data']['cost'] == 'call')]
    while any(groups):
        for group in groups:
            if group:
                yield group.popleft()


@dataclass(frozen=True)
class Span:
    path: str
    start: tuple
    end: tuple

    @classmethod
    def parse(cls, query):
        match = RANGE.fullmatch(query)
        if not match:
            return None
        path, line, col, end, last = match.groups()
        if end and bool(col) != bool(last):
            raise ValueError(f'mixed line and column range: {query}')
        start = int(line), int(col or 1)
        finish = int(end or line), int(last or col) if col else sys.maxsize
        if min(*start, *finish) < 1 or finish < start:
            raise ValueError(f'invalid source range: {query}')
        file = (ROOT / path).resolve()
        path = str(file.relative_to(ROOT)) if file.is_relative_to(ROOT) else str(file)
        return cls(path, start, finish)

    def snippet(self, lines):
        for row in range(self.start[0], min(self.end[0], len(lines)) + 1):
            lo = self.start[1] - 1 if row == self.start[0] else 0
            hi = self.end[1] if row == self.end[0] else sys.maxsize
            yield lines[row - 1][lo:hi]

    def macro_invocation(self):
        file = ROOT / self.path
        return file.is_relative_to(ROOT) and file.is_file() and any(
            re.search(r'\b(?!macro_rules\b)\w+!\s*[({\[]', line.split('//', 1)[0])
            for line in self.snippet(file.read_text().splitlines()))

    def match(self, frame):
        path, row, _, col, _ = frame
        if path != self.path or not self.start[0] <= row <= self.end[0]:
            return 0
        lo = self.start[1] if row == self.start[0] else 1
        hi = self.end[1] if row == self.end[0] else sys.maxsize
        if not col:
            return 1 if lo > 1 or hi < sys.maxsize else 2
        return 2 if lo <= col <= hi else 0


def range_facts(modules, span, macro_calls):
    file = ROOT / span.path
    if not file.is_relative_to(ROOT) or not file.is_file():
        raise NotFound(f'not found: source file {span.path}')
    rows = file.read_text().splitlines()
    if span.end[0] > len(rows) or any(col != sys.maxsize and col > len(rows[line - 1]) + 1
                                     for line, col in (span.start, span.end)):
        raise NotFound(f'not found: position outside {span.path}')
    found, unknown = [], 0
    for module in modules:
        if not any('!DIFile(' in value and module.filename(ident) == span.path for ident, value in module.meta.items()):
            continue
        locations, inline = {}, defaultdict(list)
        for ident, value in module.meta.items():
            if '!DILocation(' not in value:
                continue
            if site := re.search(r'inlinedAt: !(\d+)', value):
                inline[site[1]].append(ident)
            if (row := re.search(r'\bline: (\d+)', value)) and span.start[0] <= int(row[1]) <= span.end[0]:
                if quality := span.match(module.chain(ident)[0]):
                    locations[ident] = quality
        todo = deque(locations)
        while todo:
            outer = todo.popleft()
            for inner in inline[outer]:
                if locations.get(inner, 0) < locations[outer]:
                    locations[inner] = locations[outer]
                    todo.append(inner)
        if not locations:
            continue
        pattern = re.compile(rb'!dbg !(?:' + b'|'.join(k.encode() for k in locations) + rb')(?!\d)')
        candidates = {f.offset: f for f in module.hits(pattern)}
        for func in candidates.values():
            selected, other, unlocated = [], Counter(), 0
            scopes = set()
            for _, ir, dbg, name in func.records():
                cost = classify(ir.split('\n', 1)[0], name)
                if locations.get(dbg) != 2:
                    unknown += locations.get(dbg) == 1
                    other['instructions'] += 1
                    if cost:
                        other[cost[0]] += 1
                    unlocated += not dbg or module.attr(dbg, 'line') in ('', '0')
                    continue
                chain = module.chain(dbg)
                for i, frame in enumerate(chain):
                    if span.match(frame) == 2:
                        scopes.update(s for *_, s in chain[i:] if s)
                kind, detail = cost or (None, None)
                selected.append(fact('instruction', 'release LLVM IR',
                                     (f'{kind}: {short_name(detail)}' if cost else ir.split('\n', 1)[0].strip()) + f' @ {place(chain)}',
                                     ir=ir.strip(), cost=kind, detail=detail,
                                     locations=[dict(file=p, line=r or None, column=c or None, frame=n,
                                                     symbol=module.attr(s, 'linkageName') or None)
                                                for p, r, n, c, s in chain]))
            if selected:
                found.append((func.name, func.symbol, module.path.name, selected, dict(other), unlocated, module, scopes))
    if not found:
        yield fact('coverage', 'source / release LLVM debug locations',
                   'No attributed instructions; valid source, not a missing file or position.',
                   status='no_attributed_code', unknown_columns=unknown)
        text = '\n'.join(span.snippet(rows))
        if re.search(r'\bfn\s+\w+\s*<', text):
            hint = 'Generic declaration: no instance attributed here; select a workload that instantiates it.'
            reason = 'generic_no_instance_evidence'
        elif not text.strip() or all(line.lstrip().startswith('//') for line in text.splitlines() if line.strip()):
            hint = 'No code of its own (blank/comment selection).'
            reason = 'no_code_of_its_own'
        else:
            hint = 'Could be optimized away, not instantiated, or missing/merged debug locations.'
            reason = 'optimized_away_or_unattributed'
        yield fact('coverage', 'source / release LLVM debug locations', hint, reason=reason)
    else:
        yield fact('coverage', 'release LLVM debug locations', f'{len(found)} emitted bodies; {sum(len(f[3]) for f in found)} selected IR instructions.',
                   bodies=len(found), instructions=sum(len(f[3]) for f in found), unknown_columns=unknown)
    if unknown:
        yield fact('coverage', 'release LLVM debug locations', f'{unknown} instructions lack a column on a boundary line; excluded.',
                   unknown_columns=unknown)
    yield fact('coverage', 'release LLVM debug locations', 'Locations are compiler points, not spans; dropped or merged locations can hide attribution.',
               macro_locations='call' if macro_calls else 'compiler default')
    found.sort(key=lambda f: f[:3])
    instructions = []
    for name, symbol, cgu, selected, *_ in found:
        for row in selected:
            row['data'].update(owner=name, owner_symbol=symbol, cgu=cgu)
            row['text'] = f'{short_name(name)} | {row["text"]}'
            instructions.append(row)
    instructions.sort(key=lambda r: r['data']['cost'] is None)
    for index, (name, symbol, cgu, selected, other, unlocated, module, scopes) in enumerate(found):
        n = other.get('instructions', 0)
        costs = ', '.join(f'{other[k]} {k}' for k in COSTS if other.get(k))
        yield fact('range body', 'release LLVM IR', f'{short_name(name)}: {len(selected)} selected; rest: {n} IR ({costs or "no recognized costs"}; {unlocated} unlocated)',
                   name=name, symbol=symbol, cgu=cgu, selected=len(selected), rest=other, unlocated=unlocated)
        for sub in sorted(scopes, key=int):
            if not module.attr(sub, 'name').startswith(('{async_fn#', '{async_block#', '{async_closure#')):
                continue
            layout = module.future(sub)
            if not layout:
                yield fact('coverage', 'LLVM debug types', 'Async state layout unavailable or ambiguous.')
                continue
            _, _, states = layout
            located = [s for s in states if (m := RANGE.fullmatch(s['location'])) and
                       m[1] == span.path and span.start[0] <= int(m[2]) <= span.end[0]]
            if not located and states:
                yield fact('coverage', 'LLVM debug types', 'Expression-to-state mapping unavailable; listing suspension layouts, not live values.')
            yield from layouts_facts((layout[0], layout[1], located or states), exact=bool(located))
        if index == 0:
            yield instructions[0]
    yield from instructions[1:]


def changed_queries(rev):
    rev = git('rev-parse', '--verify', '--end-of-options', f'{rev}^{{commit}}')
    paths = git('diff', '--name-only', '-z', '--no-renames', '--diff-filter=AMT', rev, '--', '*.rs')
    for path in sorted(filter(None, paths.split('\0'))):
        diff = git('diff', '--no-ext-diff', '--no-textconv', '--no-color', '--unified=0', rev, '--', path)
        for start, count in re.findall(r'^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@', diff, re.M):
            if n := int(count or 1):
                yield f'{path}:{start}-{int(start) + n - 1}'


def compare(old_modules, new_modules, opts):
    old = resolve(old_modules, opts.function) if old_modules else None
    new = resolve(new_modules, old.name if old and opts.function.startswith(('_R', '__R', '_ZN', '__ZN')) else opts.function)
    if not old and old_modules and new:
        old = resolve(old_modules, new.name)
    if not old and not new:
        if opts.view in ('source', 'facts'):
            after = layout_report(new_modules, opts.function)
            before = layout_report(old_modules, opts.function)
            if after or before:
                lines = (list(unified_diff(before, after, n=0, lineterm='')) or ['no changes']) if old_modules else after
                return [fact('layout', 'LLVM debug types', line) for line in lines]
        raise NotFound(f'not found: {opts.function} (no emitted body; select its workload target)')
    if opts.view in ('source', 'facts'):
        if not old_modules:
            return list(symbol_facts(new_modules, new, opts.capture))
        after, events = source(new) if new else ('not found', [])
        before, old_events = source(old) if old else ('not found', [])
        delta = [f'- {before}', f'+ {after}'] if before != after else []
        old_layout = old.layout if old else None
        new_layout = new.layout if new else None
        if (old_layout and old_layout[1]) != (new_layout and new_layout[1]):
            delta += [f'{sign} future {item[1]} B' for sign, item in (('-', old_layout), ('+', new_layout)) if item]
        lines = delta + changes(old_events, events) or ['no cost-site changes (use --view ir for code changes)']
    elif old_modules:
        lines = list(unified_diff(view(old, opts.view, True) if old else [], view(new, opts.view, True) if new else [],
                                  fromfile=opts.against, tofile='working tree', n=0, lineterm='')) or ['no changes']
    else:
        lines = view(new, opts.view, False) or ['no missed-inline remarks']
    out = list(inline_facts(new_modules, old.name)) if old and not new else []
    if old and not new and not out:
        before = {f.name for m in old_modules for f in m.functions}
        added = sorted({f.name for m in new_modules for f in m.functions} - before)
        out.extend(fact('suggestion', 'release LLVM IR', f'new name (possible rename): {name}',
                        name=name, selector=name, asm_instructions=None, package=opts.package)
                   for name in get_close_matches(old.name, added, n=3, cutoff=.5))
    return out + [fact('view', f'compiler {opts.view}', line) for line in lines]


def build_options(opts):
    args = ['--' + flag.replace('_', '-') for flag in ('same_code', 'costgate', 'macro_call_sites', 'no_default_features') if getattr(opts, flag)]
    for flag in ('manifest_path', 'package', 'bin', 'example', 'test', 'features', 'target', 'toolchain', 'profile', 'against', 'profile_capture'):
        if value := getattr(opts, flag):
            args += ['--' + flag.replace('_', '-'), str(value)]
    return args


def report(opts, results):
    # Page by fact (not by byte) and round-robin queries on the compact page.
    pending = deque((i, iter(r['facts'])) for i, r in enumerate(results))
    pairs = []
    while pending:
        i, rows = pending.popleft()
        if (row := next(rows, None)) is not None:
            pairs.append((i, row))
            pending.append((i, rows))
    limit = 11 if opts.view == 'source' else 100
    shown = {}
    page_size, remaining = 0, 1770  # reserve room for the page notice and next command
    for i, row in pairs[opts.offset:opts.offset + limit]:
        if opts.view == 'source':
            text = ' '.join(row['text'].split())
            if row['kind'] == 'site' and len(text) > 132:
                d = row['data']
                outer = d['location'].rsplit(' <- ', 1)[-1]
                target = d['detail'].rsplit('::', 1)[-1] if d['reason'] else short_name(d['detail'])
                why = f" [{d['reason'].removeprefix(' [not inlined: ').removesuffix(']')}]" if d['reason'] else ''
                text = f"{d['cost']}: {target}{why} @ {outer}"
            row = {**row, 'text': text if len(text) <= 132 else text[:59] + '…' + text[-72:]}
            remaining -= len(row['text']) + min(len(row['source']), 66) + 4
            if i not in shown:
                remaining -= min(len(results[i]['query']), 125) + 16
            if remaining < 0:
                break
        shown.setdefault(i, []).append(row)
        page_size += 1
    out = [{**results[i], 'facts': rows, 'omitted': len(results[i]['facts']) - len(rows)} for i, rows in shown.items()]
    omitted = len(pairs) - page_size
    base = ['python3', 'scripts/ir-debug.py', *build_options(opts)]
    if opts.json:
        base += ['--json']
    if opts.list:
        base += ['--list']
    selectors = ['--changed', opts.changed] if opts.changed else (['--input-json', opts.input_json] if opts.input_json and opts.input_json != '-' else ['--', *opts.queries])
    next_offset = opts.offset + page_size
    if next_offset < len(pairs):
        next_args = [*base, '--view', 'facts' if opts.view == 'source' else opts.view, '--offset', str(next_offset), *selectors]
    elif opts.view != 'ir' and not opts.list:
        next_args = [*base, '--view', 'ir', *selectors]
    else:
        next_args = [*base, '--list']
    if results and any(row['kind'] == 'suggestion' for row in results[0]['facts']):
        pick = next(row for row in results[0]['facts'] if row['kind'] == 'suggestion')
        next_args = [*base, *(['-p', pick['data']['package']] if not opts.package and pick['data'].get('package') else []),
                     '--', pick['data']['selector']]
    if results and results[0]['status'] == 'build_failed':
        next_args = ['cargo', '+' + opts.toolchain, 'check', *(['-p', opts.package] if opts.package else [])]
    if not opts.macro_call_sites and any(row['data'].get('status') == 'no_attributed_code' for r in out for row in r['facts']):
        next_args = [*base, '--macro-call-sites', *selectors]
    next_command = shlex.join(next_args)
    if opts.json:
        print(json.dumps(dict(version=1, results=out, omitted=omitted, omitted_queries=len(results) - len(out),
                              next=next_command), ensure_ascii=False))
    else:
        for r in out:
            label = r['query'][:125]
            print(f'{label}: {r["status"]}')
            for row in r['facts']:
                src = row['source']
                if opts.view == 'source' and len(src) > 66:
                    src = '…' + src[-65:]
                text = row['text'].replace('\n', ' ') if opts.view == 'source' else row['text']
                print(text if row['kind'] == 'view' else f'{text} [{src}]')
        if omitted:
            print(f'… {omitted} facts and {len(results) - len(out)} whole queries omitted on this page')
        if opts.view == 'source' and len(next_command) > 330:
            print(f'Next: repeat with --view {"facts" if next_offset < len(pairs) else "ir"}'
                  + (f' --offset {next_offset}' if next_offset < len(pairs) else '') + ' (same selectors and build options)')
        else:
            print('Next: ' + next_command)
    return max((dict(found=0, not_found=3, ambiguous=4, build_failed=5)[r['status']] for r in results), default=0)


def load_capture(path):
    path = path / 'profile.json' if path.is_dir() else path
    profile = json.loads(path.read_text())
    if not isinstance(profile, dict) or profile.get('version') != 1:
        raise ValueError(f'unsupported prof-assert capture: {path}')
    lost, settings, workload = (profile.get(k) for k in ('lost', 'settings', 'workload'))
    if (type(lost) is not int or lost < 0 or not isinstance(settings, list) or len(settings) < 6 or
            not isinstance(settings[5], str) or not isinstance(workload, list) or not workload or
            not all(isinstance(v, str) for v in workload) or not isinstance(profile.get('sha256'), str) or
            not isinstance(profile.get('rows'), list)):
        raise ValueError(f'invalid prof-assert capture: {path}')
    for row in profile['rows']:
        if not isinstance(row, list) or len(row) != 6:
            raise ValueError(f'invalid prof-assert row: {path}')
        _, mode, frames, cut, count, weight = row
        if (mode not in ('user', 'kernel', 'unclassified') or not isinstance(frames, list) or
                not all(isinstance(f, str) for f in frames) or type(cut) is not bool or
                type(count) is not int or count <= 0 or type(weight) is not int or weight < 0):
            raise ValueError(f'invalid prof-assert row: {path}')
    return dict(profile, source=str(path))


def inferred_package(query, span):
    if span:
        for path in (ROOT / span.path).parents:
            if not path.is_relative_to(ROOT):
                break
            manifest = path / 'Cargo.toml'
            if manifest.is_file() and (package := tomllib.loads(manifest.read_text()).get('package')):
                return package['name']
    elif match := re.match(r'^([\w-]+)::', query):
        name = match[1].replace('_', '-')
        if (ROOT / 'crates' / name / 'Cargo.toml').is_file():
            return name
        manifest = ROOT / 'Cargo.toml'
        if manifest.is_file() and tomllib.loads(manifest.read_text()).get('package', {}).get('name') == name:
            return name
    return None


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('queries', nargs='*', help='symbols or FILE:LINE, FILE:LINE-LINE, FILE:LINE:COL, '
                  'FILE:LINE:COL-LINE:COL (rustc columns, 1-based, end inclusive)')
    p.add_argument('--changed', metavar='REV', help='select added/modified tracked Rust lines in the worktree against REV')
    p.add_argument('--input-json', metavar='FILE', help='read an array of the same selector strings from FILE, or - for stdin')
    p.add_argument('--json', action='store_true', help='emit the versioned result envelope')
    p.add_argument('--offset', type=int, default=0, help='skip this many facts (see the next command)')
    p.add_argument('--against', metavar='REV')
    p.add_argument('--view', choices=['source', 'facts', 'asm', 'ir', 'mir', 'remarks'], default='source')
    p.add_argument('--profile-capture', type=Path, help='prof-assert capture directory or profile.json')
    p.add_argument('--macro-call-sites', action='store_true', help='collapse macro locations to invocation sites')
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
    if sum(map(bool, (opts.queries, opts.changed, opts.input_json))) > 1:
        p.error('choose positional selectors, --input-json or --changed')
    if opts.offset < 0:
        p.error('--offset must be nonnegative')
    if not (opts.queries or opts.changed or opts.input_json or opts.list):
        p.error('supply a selector, --changed, --input-json or --list')
    if opts.costgate and sys.platform != 'linux':
        p.error('--costgate needs Linux; choose a native Cargo target instead')
    if (opts.costgate or opts.same_code) and (opts.manifest_path or opts.package or opts.bin or opts.example or opts.test
                                             or opts.features or opts.no_default_features or opts.profile != 'release'):
        p.error('a measured harness fixes the Cargo target, features and profile')
    if opts.manifest_path and (opts.manifest_path.is_absolute() or '..' in opts.manifest_path.parts):
        p.error('--manifest-path must be relative to the repository')
    if not opts.toolchain:
        opts.toolchain = runpy.run_path(str(ROOT / 'perf/costgate.py'))['RUST'] if opts.costgate else 'stable'
    def result(query, status, facts):
        return dict(query=query, status=status, facts=facts)

    if opts.input_json:
        opts.queries = json.loads(sys.stdin.read() if opts.input_json == '-' else Path(opts.input_json).read_text())
        if not isinstance(opts.queries, list) or not all(isinstance(q, str) and q for q in opts.queries):
            p.error('--input-json expects an array of nonempty strings')
    if opts.changed:
        opts.queries = list(changed_queries(opts.changed))
    if not opts.queries and not opts.list:
        return report(opts, [result(opts.changed or '', 'found', [fact('coverage', 'git diff' if opts.changed else 'input', 'No selectors')])])
    if opts.list and (opts.changed or len(opts.queries) > 1):
        p.error('--list accepts at most one name filter')
    parsed = [(q, None if opts.list else Span.parse(q)) for q in opts.queries] or [('', None)]
    if any(span for _, span in parsed) and (opts.against or opts.view not in ('source', 'ir', 'facts')):
        p.error('source selections support --view source, facts or ir; use --changed for revision ranges')
    packages = [inferred_package(q, s) for q, s in parsed]
    inferred = set(filter(None, packages))
    cache = ROOT / 'target/ir-debug'
    built, results = {}, []
    requested, macro_calls = opts.package, opts.macro_call_sites
    opts.capture = load_capture(opts.profile_capture) if opts.profile_capture else None
    for (query, span), package in zip(parsed, packages):
        opts.function = query
        opts.package = requested or (None if opts.manifest_path or opts.same_code or opts.costgate else
                                     package or (next(iter(inferred)) if len(inferred) == 1 else None))
        try:
            if span and not (ROOT / span.path).is_file():
                raise NotFound(f'not found: source file {span.path}')
            opts.macro_call_sites = macro_calls or bool(span and span.macro_invocation())
            key = opts.package, opts.macro_call_sites
            if key not in built:
                try:
                    before = []
                    if opts.against:
                        base = git('rev-parse', '--verify', '--end-of-options', f'{opts.against}^{{commit}}')
                        before = build(snapshot(base, cache), cache / base, opts)
                    built[key] = before, build(ROOT, cache / 'working', opts)
                except (ValueError, OSError, subprocess.CalledProcessError) as error:
                    built[key] = error
            pair = built[key]
            if isinstance(pair, Exception):
                results.append(result(query, 'build_failed', [fact('error', 'Cargo', str(pair))]))
                continue
            before, after = pair
            if opts.list:
                names = lambda group: {f.name for m in group for f in m.functions if query in f.name}
                a, b = names(before), names(after)
                lines = ['- ' + f for f in sorted(a - b)] + ['+ ' + f for f in sorted(b - a)] if before else sorted(b)
                facts = [fact('name', 'release LLVM IR', line) for line in lines or ['no emitted name changes' if before else 'no matches']]
            elif span:
                facts = list(range_facts(after, span, opts.macro_call_sites))
                if opts.view == 'ir':
                    for row in facts:
                        if row['kind'] == 'instruction':
                            row['text'] = row['data']['ir'] + ' ; ' + row['text']
            else:
                facts = compare(before, after, opts)
            results.append(result(query, 'found', facts))
        except (Ambiguous, NotFound) as error:
            matches = getattr(error, 'matches', ())
            if not matches and isinstance(error, NotFound) and not span:
                names = sorted({f.name for m in after for f in m.functions})
                matches = [(name, name, None) for name in get_close_matches(query_key(query), names, n=8, cutoff=.52)]
            inline = list(inline_facts(after, query)) if isinstance(error, NotFound) and not span else []
            facts = [fact('error', 'release LLVM IR / source', str(error)), *inline, *(
                fact('suggestion', 'release LLVM IR / asm', f'did you mean {name}?' +
                     (f' {size} asm insns;' if size else '') + f' (-- {shlex.quote(sym)})',
                     name=name, selector=sym, asm_instructions=size, package=opts.package)
                for name, sym, size in matches)]
            results.append(result(query, 'ambiguous' if isinstance(error, Ambiguous) else 'not_found', facts))
    opts.macro_call_sites = macro_calls
    opts.package = requested or (next(iter(inferred)) if len(inferred) == 1 and not opts.manifest_path and not opts.same_code and not opts.costgate else None)
    return report(opts, results)


if __name__ == '__main__':
    try:
        sys.exit(capture() if WRAPPER in os.environ else main())
    except BrokenPipeError:
        sys.stdout = open(os.devnull, 'w')
        sys.exit(0)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f'ir-debug: {error}', file=sys.stderr)
        sys.exit(2)