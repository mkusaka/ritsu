"""Report which production code the proofs and Loom clients actually check.

Production and its checkers share source text through include!. This script
follows those includes, reads which shared macros each client expands and
lists the gaps. It reads text only. An expansion shows that a proof parses
the body, not that its contract is strong. See docs/proof-coverage.md.

    python3 scripts/proof-coverage.py           print the report
    python3 scripts/proof-coverage.py --check   fail on gaps not in the baseline
    python3 scripts/proof-coverage.py --update  rewrite the baseline

The baseline holds the reviewed gaps. The table is printed, never committed,
so that two branches that add proofs do not conflict.
"""
from collections import Counter, defaultdict
from pathlib import Path
import os
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
BASELINE = "docs/proof-gaps.txt"

EVENT = re.compile(
    r"\bmacro_rules!\s*(?P<define>\w+)\s*[{(]"
    r"|\bmod\s+(?P<mod>\w+)\s*(?P<open>[;{])"
    r"|\bfn\s+(?P<fn>\w+)"
    r"|(?<![\w$])(?P<call>\w+)\s*!\s*[({\[]"
)
LITERAL = re.compile(
    r"//[^\n]*|/\*|b?r(?P<hash>#*)\".*?\"(?P=hash)"
    r"|b?\"(?:[^\"\\]|\\.)*\"|b?'(?:[^'\\\n]|\\[^\n][^'\n]*)'",
    re.S,
)
# A deliberately narrow list. It names operations that settle a race or
# change a shared collection. Plain field assignments are not recognized.
ATOMIC = re.compile(
    r"\.(?:compare_exchange(?:_weak)?|fetch_\w+|swap|store)\s*\([^;]*?"
    r"\b(?:Ordering::\w+|Relaxed|Acquire|Release|AcqRel|SeqCst)\b"
)
LOCKED = re.compile(r"\.(?:lock|try_lock)\s*\(\)|\block\s*\(")
CHANGE = re.compile(
    r"\.(?:insert|remove|push|push_back|push_front|pop|pop_front|pop_back|take|replace"
    r"|drain|clear|append|retain|split_off)\s*\(|\bmem::(?:take|replace|swap)\s*\("
)


def blank(text):
    """Replace comments and literals by spaces without moving offsets."""
    out, position = [], 0
    while match := LITERAL.search(text, position):
        end = match.end()
        if match.group() == "/*":
            depth = 1
            while depth and (token := re.compile(r"/\*|\*/").search(text, end)):
                depth += 1 if token.group() == "/*" else -1
                end = token.end()
            if depth:
                end = len(text)
        out.append(text[position:match.start()])
        out.append(re.sub(r"[^\n]", " ", text[match.start():end]))
        position = end
    return "".join(out) + text[position:]


def close(code, start):
    """Return the offset after the group that opens at start."""
    depth = 0
    for match in re.compile(r"[({\[\])}]").finditer(code, start):
        depth += 1 if match.group() in "({[" else -1
        if depth == 0:
            return match.end()
    return len(code)


def body(code, start):
    """Find a function body, skipping its signature. None for a declaration."""
    depth = 0
    for match in re.compile(r"[({\[\])};]").finditer(code, start):
        token = match.group()
        if token == "{" and depth == 0:
            return match.start(), close(code, match.start())
        if token == ";" and depth == 0:
            return None
        if token in "({[":
            depth += 1
        elif token != ";":
            depth -= 1
            if depth < 0:
                return None
    return None


class Source:
    """The includes, modules, macros and functions of one file, in order."""

    def __init__(self, path):
        text = path.read_text()
        self.path, self.code = path, blank(text)
        self.events, self.macros, self.functions = [], {}, []
        definition = 0
        for match in EVENT.finditer(self.code):
            start, end = match.span()
            if name := match["define"]:
                definition = close(self.code, end - 1)
                inner = re.findall(r"(?<![\w$])(\w+)!\s*[({\[]", self.code[end:definition])
                self.macros[name] = set(inner)
                self.events.append(("define", start, definition, name))
            elif name := match["fn"]:
                if span := body(self.code, end):
                    self.functions.append((name, start, *span, start < definition))
            elif start < definition:
                continue
            elif name := match["mod"]:
                attributes = re.search(r"(?:#\[[^\]]*\]\s*|pub(?:\([^)]*\))?\s*)*$", self.code[:start])
                attributes = text[attributes.start():start]
                override = re.search(r'path\s*=\s*(?:r#*)?"([^"]*)"', attributes)
                inline = match["open"] == "{"
                stop = close(self.code, end - 1) if inline else end
                # Drop negated conditions, then look for a required one.
                gate = re.sub(r"not\s*\((?:[^()]|\([^()]*\))*\)", "", attributes)
                if re.search(r"cfg\s*\(\s*(?:all\s*\(\s*)?kani\b", gate):
                    dev = "kani"  # None of the roots indexed here enables Kani.
                else:
                    dev = "test" if re.search(r"cfg\s*\([^\]]*\btest\b", gate) else None
                feature = re.search(r'cfg\s*\([^\]]*feature\s*=\s*"([^"]*)"', gate)
                self.events.append(
                    ("mod", start, stop, name, inline, override and override[1], dev, feature and feature[1])
                )
            elif match["call"] == "include":
                if target := re.match(r'\s*(?:r#*)?"([^"]*)"', text[end:]):
                    self.events.append(("include", start, end, target[1]))
            else:
                arguments = self.code[end:close(self.code, end - 1) - 1]
                passed = re.findall(r"\w+", arguments) if re.fullmatch(r"[\s\w,]*", arguments) else []
                self.events.append(("call", start, end, match["call"], passed))
        self.tests = [(e[1], e[2], e[6]) for e in self.events if e[0] == "mod" and e[4] and e[6]]

    def tested(self, offset, production=True):
        return any(start <= offset < end for start, end, dev in self.tests if production or dev == "kani")


class Tree:
    def __init__(self, root):
        self.root, self.cache = Path(root).resolve(), {}
        self.missing, self.features = set(), defaultdict(set)
        # Macros that one crate exports and another imports by path.
        self.exported = {
            name: path
            for path in sorted(self.root.glob("crates/*/src/**/*.rs"))
            for name in re.findall(r"#\[macro_export\]\s*macro_rules!\s*(\w+)", self.source(path).code)
        }

    def name(self, path):
        return path.relative_to(self.root).as_posix()

    def source(self, path):
        if path not in self.cache:
            self.cache[path] = Source(path)
        return self.cache[path]

    def walk(self, start, production=False):
        """Expand one crate or proof root in textual order.

        Returns visited files with the module that contains each, and the
        (file, macro) pairs it expands with the modules that expand them.
        """
        files, used = defaultdict(set), defaultdict(set)
        scope = dict(self.exported) if production else {}

        def credit(name, module, seen=()):
            owner = scope.get(name)
            if owner and name not in seen:
                used[owner, name].add(module)
                for inner in self.source(owner).macros[name]:
                    credit(inner, module, (*seen, name))

        def visit(path, module, stack, feature=None):
            nonlocal scope
            if path in stack:
                return
            files[path].add(module)
            if production:
                self.features[path].add(feature)
            source, restore = self.source(path), []
            for event in source.events:
                kind, begin, end, name = event[:4]
                while restore and begin >= restore[-1][0]:
                    scope = restore.pop()[1]
                if source.tested(begin, production):
                    continue
                if kind == "define":
                    scope[name] = path
                elif kind == "call":
                    for used_name in (name, *event[4]):
                        credit(used_name, module)
                elif kind == "include":
                    target = Path(os.path.normpath(path.parent / name))
                    if target.is_file():
                        visit(target, module, (*stack, path), feature)
                    else:
                        self.missing.add(f"{self.name(path)} -> {name}")
                elif event[4]:
                    restore.append((end, dict(scope)))
                elif event[6] != "kani" and not (production and event[6]):
                    if event[5]:
                        options = [path.parent / event[5]]
                    else:
                        nested = path.parent / path.stem
                        bases = (path.parent, nested) if path.name in ("lib.rs", "main.rs", "mod.rs") else (nested, path.parent)
                        options = [b / tail for b in bases for tail in (f"{name}.rs", f"{name}/mod.rs")]
                    target = next((Path(os.path.normpath(o)) for o in options if o.is_file()), None)
                    if target:
                        saved = dict(scope)
                        visit(target, target, (*stack, path), event[7] or feature)
                        scope = saved
                    else:
                        self.missing.add(f"{self.name(path)} -> mod {name}")
            if restore:
                scope = restore[0][1]

        visit(start, start, ())
        return files, used


class Coverage:
    def __init__(self, root=ROOT):
        self.tree = tree = Tree(root)
        base = tree.root
        glob = lambda *patterns: sorted(p for pattern in patterns for p in base.glob(pattern))
        self.sources = glob("crates/*/src/**/*.rs")
        self.loom = glob("crates/*/loom/tests/*.rs")
        self.tests = glob("crates/*/tests/*.rs")
        always = glob("crates/*/proofs/*.rs")
        chosen = glob("crates/verus-async/temporal/*.rs", "crates/verus-memory/irc11/*.rs")
        scripts = "\n".join(p.read_text() for p in glob("scripts/*.sh", "crates/*/*.sh"))
        included = {
            Path(os.path.normpath(p.parent / e[3]))
            for p in always + chosen
            for e in tree.source(p).events
            if e[0] == "include"
        }
        # check.sh runs every file in proofs. The other two directories also
        # hold modules, which scripts may copy to build a mutation. Take what
        # a script passes to Verus or assigns to a variable, and what nothing includes.
        commands = "\n".join(
            line for line in scripts.replace("\\\n", " ").splitlines()
            if re.search(r'verus"\s|^\s*\w+=', line, re.I) and not re.search(r"\bsed\b", line)
        )
        named = {p for p in chosen if f"{p.parent.name}/{p.name}" in commands}
        self.roots = always + [p for p in chosen if p in named or p not in included]
        self.unrun = [
            p for p in self.roots
            if p not in always and p not in named and not re.search(rf"(?<!\w){p.stem}(?!\w)", scripts)
        ]

        self.production, self.expanded = defaultdict(set), defaultdict(set)
        for crate in glob("crates/*/src/lib.rs"):
            files, used = tree.walk(crate, production=True)
            for path, modules in files.items():
                self.production[path] |= modules
            for key, modules in used.items():
                self.expanded[key] |= modules
        self.checks = {}
        for kind, clients in (("proof", self.roots), ("loom", self.loom), ("test", self.tests)):
            for client in clients:
                files, used = tree.walk(client)
                self.checks[client] = (kind, files, used)

        sources = set(self.sources)
        # A shared body is any source that something includes, or that an
        # outside client loads by path. Step files count even when unused.
        self.shared = {p for p in sources if p.name.endswith("_steps.rs")}
        for path in list(tree.cache):
            for event in tree.source(path).events:
                if event[0] == "include":
                    self.shared.add(Path(os.path.normpath(path.parent / event[3])))
        # An ordinary test that loads a file by path checks no shared body.
        for client, (kind, files, _) in self.checks.items():
            if kind != "test" or "loom::" in tree.source(client).code:
                self.shared |= set(files)
        self.shared &= sources

        self.clients = defaultdict(lambda: defaultdict(set))
        self.units = {}
        for path in self.shared:
            source = tree.source(path)
            self.units[path] = sorted(source.macros)
            if not source.macros:
                self.units[path] = [None]
        for client, (kind, files, used) in self.checks.items():
            for path, macro in used:
                self.clients[path, macro][kind].add(client)
            for path in files:
                if self.units.get(path) == [None]:
                    self.clients[path, None][kind].add(client)

    def bridges(self, root):
        """Connected roots that share a model file with an unconnected one."""
        sources, models = set(self.sources), set(self.checks[root][1])
        return [
            other for other in self.roots
            if other != root and models & set(self.checks[other][1]) and sources & set(self.checks[other][1])
        ]

    def users(self, path, macro):
        return self.production.get(path, set()) if macro is None else self.expanded.get((path, macro), set())

    def direct(self, mixed=False):
        """Functions that change shared state without calling a shared body.

        One call clears the whole function, so with mixed the result holds the
        functions that were cleared although they also change state themselves.
        """
        names = set()
        for path in self.shared:
            source = self.tree.source(path)
            names |= {f[0] for f in source.functions if f[4] or source.macros == {}}
        # Arc::strong_count and Arc::downgrade must not count as a call to a shared weak owner.
        names -= {"strong_count", "downgrade", "new", "drop", "poll", "get", "clone", "wake", "next", "len", "is_empty"}
        # WebSocket proof roots also expose From::from, Utf8::push and a readiness predicate.
        # Unrelated conversions, queue pushes and future::ready are not proof links.
        names -= {"from", "push", "ready"}
        call = re.compile(r"(?<![.\w])(\w+)(?:::<[^>]*>)?\s*\(")
        found = {}
        for path in sorted(set(self.production) - self.proved()):
            source = self.tree.source(path)
            for name, start, begin, end, _ in source.functions:
                if source.tested(start):
                    continue
                inner = [f for f in source.functions if begin < f[1] and f[3] <= end]
                code = source.code[begin:end]
                for other in inner:
                    code = code.replace(source.code[other[1]:other[3]], "")
                atomic = ATOMIC.search(code)
                locked = LOCKED.search(code) and CHANGE.search(code)
                if (atomic or locked) and mixed == bool(names & set(call.findall(code))):
                    line = source.code.count("\n", 0, start) + 1
                    found.setdefault((path, name), []).append((line, "atomic" if atomic else "lock"))
        return found

    def proved(self):
        return {p for p in self.shared if any(self.clients[p, m]["proof"] for m in self.units[p])}

    def label(self, path, macro):
        return self.tree.name(path) + (f" {macro}!" if macro else "")

    def gaps(self):
        """Reviewable lines. Line numbers are left out so edits do not move them."""
        lines = [f"missing-source  {item}" for item in self.tree.missing]
        for path in self.shared:
            for macro in self.units[path]:
                users, clients = self.users(path, macro), self.clients[path, macro]
                label = self.label(path, macro)
                if not users:
                    lines.append(f"no-production  {label}")
                if not clients["proof"]:
                    # Emitters local to production carry no protocol text.
                    if macro and not re.search(r"\bfn\s+\w", self.definition(path, macro)):
                        continue
                    lines.append(f"no-proof  {label}")
        sources = set(self.sources)
        for client in self.roots:
            if not sources & set(self.checks[client][1]):
                kind = "model-only" if self.bridges(client) else "no-source"
                lines.append(f"{kind}  {self.tree.name(client)}")
        lines += [f"not-run  {self.tree.name(p)}" for p in self.unrun]
        for (path, name), sites in self.direct().items():
            lines += [f"direct  {self.tree.name(path)} {name}"] * len(sites)
        return sorted(lines)

    def definition(self, path, macro):
        source = self.tree.source(path)
        return "".join(source.code[e[1]:e[2]] for e in source.events if e[0] == "define" and e[3] == macro)


def short(coverage, paths):
    names = sorted(coverage.tree.name(p) for p in paths)
    return ", ".join(re.sub(r"^crates/|\.rs$|src/|loom/tests/|(?<=/)tests/", "", n) for n in names)


def modules(coverage, paths):
    """Name production modules and the feature that each one needs, if any."""
    cells = []
    for path in sorted(paths, key=coverage.tree.name):
        needed = coverage.tree.features[path]
        note = "" if None in needed else f" ({', '.join(sorted(needed))})"
        cells.append(short(coverage, [path]) + note)
    return ", ".join(cells)


def table(coverage):
    gaps = coverage.gaps()
    counts = Counter(line.partition("  ")[0] for line in gaps)
    roots, sources = coverage.roots, set(coverage.sources)
    linked = sum(bool(sources & set(coverage.checks[r][1])) for r in roots)
    units = [(p, m) for p in coverage.shared for m in coverage.units[p]]
    out = [
        f"{len(coverage.shared)} shared bodies with {len(units)} macros or plain files. "
        f"{linked} of {len(roots)} proof roots reach production source.",
        "",
        "| Gap | Count |",
        "| --- | --- |",
        *(f"| {kind} | {counts[kind]} |" for kind in ("no-production", "no-proof", "no-source", "model-only", "not-run", "direct")),
        "",
        "| Shared body | Production modules | Proof roots | Loom |",
        "| --- | --- | --- | --- |",
    ]
    for path, macro in sorted(units, key=lambda u: (coverage.tree.name(u[0]), u[1] or "")):
        clients = coverage.clients[path, macro]
        proofs = sorted(clients["proof"], key=coverage.tree.name)
        # Large irc11 files are reached from many roots. Keep rows readable.
        shown = short(coverage, proofs[:4]) + (f" and {len(proofs) - 4} more" if len(proofs) > 4 else "")
        label = short(coverage, [path]) + (f" `{macro}!`" if macro else "")
        cells = [label, modules(coverage, coverage.users(path, macro)), shown, short(coverage, clients["loom"])]
        out.append("| " + " | ".join(cell or "none" for cell in cells) + " |")
    out += ["", "| Proof root without production source | Connected roots with the same model |", "| --- | --- |"]
    for root in roots:
        if not sources & set(coverage.checks[root][1]):
            linked = coverage.bridges(root)
            shown = short(coverage, linked[:4]) + (f" and {len(linked) - 4} more" if len(linked) > 4 else "")
            out.append(f"| {short(coverage, [root])} | {shown or 'none'} |")
    out += ["", "| Cleared by a shared step, but also changes state directly | Lines |", "| --- | --- |"]
    for (path, name), sites in sorted(coverage.direct(mixed=True).items(), key=lambda i: (coverage.tree.name(i[0][0]), i[0][1])):
        out.append(f"| {short(coverage, [path])} {name} | {', '.join(f'{line} ({kind})' for line, kind in sites)} |")
    return "\n".join(out)


def compare(approved, observed):
    approved, observed = Counter(approved), Counter(observed)
    return [
        f"{label}: {item}"
        for label, diff in (("new gap", observed - approved), ("closed gap", approved - observed))
        for item in sorted(diff.elements())
    ]


def baseline(root):
    lines = (Path(root) / BASELINE).read_text().splitlines()
    return [line for line in lines if line and not line.startswith("#")]


def main(arguments):
    coverage = Coverage()
    if arguments == ["--check"]:
        changes = compare(baseline(ROOT), coverage.gaps())
        print("\n".join(changes))
        if changes:
            raise SystemExit(f"Review the change, then run scripts/proof-coverage.py --update to accept it in {BASELINE}")
        print(f"Checked {len(coverage.shared)} shared bodies and {len(coverage.roots)} proof roots")
    elif arguments == ["--update"]:
        path = ROOT / BASELINE
        header = [line for line in path.read_text().splitlines() if line.startswith("#")] if path.exists() else []
        path.write_text("\n".join(header + coverage.gaps()) + "\n")
    elif not arguments:
        print(table(coverage))
        print()
        print("\n".join(coverage.gaps()))
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
