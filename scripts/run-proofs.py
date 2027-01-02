"""Check proof roots in parallel, skipping those whose inputs already passed.

    python3 scripts/run-proofs.py --changed [REV]  what your commits and edits affect
    python3 scripts/run-proofs.py --all            every root this machine can check
    python3 scripts/run-proofs.py FILE...          the named roots or source checks

Add --controls to print the control suites that read a changed file, --list to print the selection without running it, --fresh to ignore earlier
results and -j N to set the number of parallel checks. REV defaults to the
merge base with origin/main. See docs/proof-guide.md.

A root is one Verus invocation. Its inputs are the files it reaches through
include! and module declarations. A source check is a script that compares or
projects production text. Its inputs include the files the script opens and
those the verifier reads through generated roots.
A passing result is stored under a hash of the inputs and the verifier, so an
edit to any of them runs the check again. Failures are never stored.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import traceback
import urllib.request

from kani_checks import CASES as KANI_ROOTS, DRIVERS as KANI_INPUTS, TOOL as KANI
from proof_inputs import reached, shared, verifier_identity

ROOT = Path(__file__).resolve().parents[1]
CACHE = ".tools/proof-cache"
# Change this when the commands below change what a stored pass means.
FORMAT = "1"
SCRIPT_FORMAT = "2"
SCRIPTS = [
    *(f"scripts/{name}.py" for name in (
        "future-cuts", "ordered-set", "shared-driver", "observer-cuts", "fair-queue", "http-fields",
        "dispatch-cuts", "ring-prefix-cuts", "subscription", "driver-token", "drive-proof",
        "process-proof", "vacancy-proof", "shutdown-proof", "duty-proof", "queue-proof", "room-proof", "token-proof", "readiness-proof", "premise-links", "tls-links", "children-proof", "rights-proof", "place-proof", "closing-proof", "scopes-proof", "http-client-proof", "http-server-proof", "http-links", "ws-links", "gapclose-control",
    )),
    "crates/verus-memory/check-arena.py",
]
# These roots hold placeholders. Only their script can fill them in.
PROJECTED = {
    f"crates/ritsu/proofs/{name}.rs": f"scripts/{name}-proof.py" for name in ("process", "vacancy", "shutdown")
}
SUITES = {
    "liveness": ["scripts/temporal.sh"],
    "runtime-controls": ["scripts/slot-control.sh", "scripts/e2e.sh"],
    "io-controls": [
        "scripts/ring-control.sh", "scripts/http1-control.sh", "scripts/websocket-control.sh",
        "scripts/buffer-control.sh", "scripts/sync-control.sh", "scripts/http2-control.sh",
        "scripts/streams-control.sh", "scripts/channel-control.sh", "scripts/hpack-control.sh", "scripts/proof-kit-control.sh",
        "scripts/h3-control.sh", "scripts/qpack-control.sh", "scripts/h3-fields-control.sh",
        "scripts/timer-control.sh", "scripts/lookout-control.sh", "scripts/h2-output-control.sh", "scripts/h2-refunds-control.sh",
        "scripts/blocking-control.sh", "scripts/history-control.sh",
        "scripts/ws-session-control.sh", "scripts/tls-control.sh", "scripts/tls-send-control.sh",
    ],
    "storage-controls": ["crates/verus-memory/check-controls.sh"],
    "weak-even": ["scripts/memory.sh", "crates/verus-memory/check-controls.sh"],
    "weak-odd": ["scripts/memory.sh", "crates/verus-memory/check-controls.sh"],
}
# Where docs/memory.md and CI build the pinned weak-memory verifier
WEAK = ".tools/weak/source/target-verus/debug/verus"
TLA_REVISION = "ff97d67bd2dd1e3f277dbf182d4c907aa7b0eee8"
TLA_DIGEST = "4029d04ac2ac78bf94dd99a0bea9b98accd77aa80344187c17817f7ac3902864"


def inputs(root, start, cache, *, include_missing=False):
    """Files below root that start can read, by a scan that may only include too many."""
    return {p.relative_to(root).as_posix() for p in reached([root / start], cache, include_missing=include_missing) if p.is_relative_to(root)}


class Checks:
    def __init__(self, root=ROOT, environment=os.environ):
        self.root, self.scanned, self.digests = Path(root).resolve(), {}, {}
        # What a script opened depends on its version, so that stays here.
        self.cache, self.store = self.root / CACHE, shared(self.root) / CACHE
        local = {"Darwin arm64": "verus-arm64-macos"}.get(f"{platform.system()} {platform.machine()}", "verus-x86-linux")
        # A worktree shares the tools of the main checkout.
        folders = [self.root, *self.root.parents]
        installed = [f / ".tools" / local / "verus" for f in folders if (f / ".tools" / local / "verus").is_file()]
        self.verus = environment.get("VERUS") or str((installed or [self.root / ".tools" / local / "verus"])[0])
        self.weak = environment.get("IRC11_VERUS") or next((str(f / WEAK) for f in folders if (f / WEAK).is_file()), None)
        self.environment = dict(environment, VERUS=self.verus)
        # A debug build of the weak-memory verifier needs a deeper stack.
        self.environment.setdefault("RUST_MIN_STACK", str(64 * 1024 * 1024))
        self.versions = {}

    def launcher(self):
        """The verifier for source checks. It stores the answer of each negative control."""
        install = [sys.executable, str(Path(__file__).with_name("cached-verus.py")), "--install", self.verus]
        return subprocess.run(install, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()

    def kind(self, name):
        if name in KANI_ROOTS:
            return "kani"
        if name.endswith(".sh"):
            return "control"
        if name.endswith(".py"):
            return "script"
        return {"temporal": "temporal", "irc11": "weak"}.get(Path(name).parent.name, "proof")

    def roots(self):
        """Every root. In temporal and irc11 only the files that nothing includes."""
        always = [p.relative_to(self.root).as_posix() for p in self.root.glob("crates/*/proofs/*.rs")]
        chosen = {
            p.relative_to(self.root).as_posix()
            for folder in ("verus-async/temporal", "verus-memory/irc11")
            for p in self.root.glob(f"crates/{folder}/*.rs")
        }
        included = set()
        for name in chosen:
            included |= inputs(self.root, name, self.scanned) - {name}
        roots = [PROJECTED.get(name, name) for name in always] + sorted(chosen - included)
        return sorted({*roots, *(s for s in (*SCRIPTS, *KANI_ROOTS) if (self.root / s).is_file())})

    def trace(self, name):
        return self.cache / "reads" / (name.replace("/", "-") + ".json")

    def inputs(self, name, *, include_missing=False):
        """The files a check depends on, or None for a script never seen to pass."""
        # Shell controls always remake their mutations and inspect the diagnostics.
        if self.kind(name) == "control":
            return None
        if self.kind(name) == "kani":
            return KANI_INPUTS | inputs(self.root, name, self.scanned, include_missing=include_missing)
        if self.kind(name) != "script":
            return inputs(self.root, name, self.scanned, include_missing=include_missing)
        try:
            trace = json.loads(self.trace(name).read_text())
            if trace.get("format") != SCRIPT_FORMAT:
                return None
            reads = trace["files"]
        except (OSError, ValueError, KeyError, TypeError, AttributeError):
            return None
        return set().union(*(inputs(self.root, r, self.scanned, include_missing=include_missing) or {r} for r in reads), {name})

    def digest(self, path):
        if path not in self.digests:
            self.digests[path] = digest(self.root / path)
        return self.digests[path]

    def version(self, verifier):
        """Identify a verifier by its release and its standard library."""
        if verifier not in self.versions:
            folder = Path(verifier).resolve().parent
            # A source build has version.txt instead of version.json.
            release = [folder / name for name in ("version.json", "version.txt") if (folder / name).is_file()]
            if not release or not (folder / "vstd.vir").is_file() or not os.access(verifier, os.X_OK):
                raise SystemExit(f"No Verus release at {verifier}. Run scripts/bootstrap.sh or set VERUS")
            self.versions[verifier] = verifier_identity(verifier, self.environment)
        return self.versions[verifier]

    def key(self, name):
        files = self.inputs(name)
        if files is None:
            return None
        kind = self.kind(name)
        if kind == "kani":
            tool = self.root / KANI
            bundle = tool.parent.parent
            compiler = bundle / "toolchain/bin/rustc"
            if not tool.is_file() or not compiler.is_file():
                raise SystemExit("Run bash scripts/bootstrap.sh --kani first")
            # The driver uses the GOTO tools and bundled Kani libraries as well as CBMC.
            parts = sorted(tool.parent.iterdir()) + sorted((bundle / "lib").glob("lib*"))
            parts += [bundle / "rustc-version", compiler]
            identity = [platform.system(), platform.machine(), *(self.digest(str(part)) for part in parts)]
        else:
            verifier = self.weak if kind == "weak" else self.verus
            identity = [self.version(verifier), TLA_REVISION]
        lines = [SCRIPT_FORMAT if kind == "script" else FORMAT, name, *identity]
        lines += [f"{path} {self.digest(path)}" for path in sorted(files)]
        return hashlib.sha256("\n".join(lines).encode()).hexdigest()

    def passed(self, name):
        key = self.key(name)
        if key is None or not (self.store / "passed" / key).is_file():
            return False
        (self.store / "passed" / key).touch()
        return True

    def forget(self, days=30):
        """Drop results that no run has used for a while."""
        old = time.time() - days * 86400
        for path in (self.store / "passed").glob("*"):
            if path.stat().st_mtime < old:
                path.unlink(missing_ok=True)
        for path in (self.store / "verus").glob("*"):
            if path.stat().st_mtime < old:
                shutil.rmtree(path, ignore_errors=True)

    def record(self, name, started):
        """Store a pass unless an input changed while the check ran."""
        self.digests, self.scanned = {}, {}
        key, files = self.key(name), [self.root / path for path in self.inputs(name) or ()]
        if key and all(f.is_file() and f.stat().st_mtime < started for f in files):
            (self.store / "passed").mkdir(parents=True, exist_ok=True)
            (self.store / "passed" / key).write_text(name + "\n")

    def temporal(self):
        """Build the pinned temporal logic library once per verifier."""
        folder = self.cache / f"tla-{self.version(self.verus)[:16]}"
        library, export = folder / "libverus_temporal_logic.rlib", folder / "tla.vir"
        if not (library.is_file() and export.is_file()):
            archive = self.root / f".tools/verus-tla-{TLA_REVISION}.tar.gz"
            if not archive.is_file() or hashlib.sha256(archive.read_bytes()).hexdigest() != TLA_DIGEST:
                archive.parent.mkdir(exist_ok=True)
                url = f"https://codeload.github.com/anvil-verifier/verus-tla/tar.gz/{TLA_REVISION}"
                data = urllib.request.urlopen(url, timeout=60).read()
                if hashlib.sha256(data).hexdigest() != TLA_DIGEST:
                    raise SystemExit("The verus-tla archive does not match its pinned digest")
                archive.write_bytes(data)
            source = folder / "source"
            source.mkdir(parents=True, exist_ok=True)
            with tarfile.open(archive) as package:
                package.extractall(source, filter="data")
            subprocess.run([
                self.verus, "--crate-type=lib", "--crate-name", "verus_temporal_logic", "--export", export,
                "--compile", "--out-dir", folder, source / f"verus-tla-{TLA_REVISION}" / "src/lib.rs",
            ], check=True, stdout=subprocess.DEVNULL)
        return ["--extern", f"verus_temporal_logic={library}", "--import", f"verus_temporal_logic={export}"]

    def command(self, name):
        kind = self.kind(name)
        if kind == "kani":
            return [sys.executable, "scripts/kani_checks.py", name]
        if kind == "script":
            return [sys.executable, str(Path(__file__).resolve()), "--trace", str(self.trace(name)), name]
        if kind == "weak":
            return [self.weak, name]
        # A root can include another root for its specifications. That one is checked on its own.
        own = re.findall(r"^// verify-module: (\S+)$", (self.root / name).read_text(), re.M)
        only = [word for module in own for word in ("--verify-module", module)]
        return [self.verus, *(self.temporal() if kind == "temporal" else []), name, *only]


def edits(path, commit):
    """Describe the line ranges of path that differ from commit, if git still knows it."""
    result = subprocess.run(
        ["git", "diff", "--unified=0", commit, "--", path], cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True
    )
    for start, size, place in re.findall(r"^@@ -\S+ \+(\d+)(?:,(\d+))? @@ ?(.*)$", result.stdout, re.M):
        last = int(start) + max(int(size or 1), 1) - 1
        yield f"{path}:{start}" + (f"-{last}" if last > int(start) else "") + (f"  in {place.strip()}" if place else "")


def explain(script, reads, before):
    """Say which production text moved under a source check that failed."""
    moved = [path for path in reads if before.get("files", {}).get(path) != digest(ROOT / path)]
    lines = [f"\n{script} compares production text with text that a proof was reviewed against."]
    if before and moved:
        lines.append(f"Changed since it last passed here, at {before['commit'][:10]}:")
        for path in moved:
            lines += [f"  {line}" for line in edits(path, before["commit"])] or [f"  {path}"]
    else:
        lines.append("It has no earlier pass on this machine to compare with. It reads:")
        lines += [f"  {path}" for path in reads if "/src/" in path]
    lines += [
        "If the change only moves or renames code, update the expected text in the script.",
        "If it changes an operation, its order, a lock scope or a memory ordering, update the",
        "proof that the script feeds first. See docs/proof-guide.md.",
    ]
    print("\n".join(lines), file=sys.stderr)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else "missing"


def trace(output, script, proof_reads):
    """Run one script and record the repository inputs of it and its verifier."""
    reads, output = set(), Path(output)
    os.environ['RITSU_PROOF_INPUTS'] = str(proof_reads)

    def hook(event, arguments):
        if event == "open" and isinstance(arguments[0], (str, os.PathLike)):
            path = Path(os.path.abspath(arguments[0]))
            if path.is_relative_to(ROOT):
                if path.parent.name == '__pycache__' and path.suffix == '.pyc':
                    path = Path(importlib.util.source_from_cache(str(path)))
                reads.add(path.relative_to(ROOT).as_posix())

    def kept():
        return sorted(r for r in reads if not r.startswith((".tools/", ".git/")) and "__pycache__" not in r)

    sys.addaudithook(hook)
    sys.argv = [script]
    sys.path[0] = str(Path(script).resolve().parent)
    try:
        runpy.run_path(script, run_name="__main__")
    except SystemExit as stop:
        failed = stop.code is not None and not (isinstance(stop.code, int) and stop.code == 0)
        if isinstance(stop.code, str):
            print(stop.code, file=sys.stderr)
    except Exception:
        failed = True
        traceback.print_exc()
    else:
        failed = False
    reports = [json.loads(path.read_text()) for path in proof_reads.glob('*.json')]
    for report in reports:
        reads.update(Path(p).relative_to(ROOT).as_posix() for p in report or () if Path(p).is_relative_to(ROOT))
    files = kept()
    if failed:
        try:
            before = json.loads(output.read_text())
        except (OSError, ValueError):
            before = {}
        explain(script, files, before if isinstance(before, dict) else {})
        return 1
    if None in reports:
        output.unlink(missing_ok=True)
        print(f"Not storing a script pass: incomplete verifier inputs for {script}")
        return 0
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, stdout=subprocess.PIPE, text=True).stdout.strip()
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps({"format": SCRIPT_FORMAT, "commit": commit, "files": {f: digest(ROOT / f) for f in files}}, indent=1))
    return 0


def verify(checks, name):
    start = time.monotonic()
    if checks.kind(name) == "control":
        with tempfile.TemporaryDirectory() as folder:
            errors = Path(folder) / 'errors'
            env = dict(checks.environment, VERUS=checks.launcher(), RITSU_CONTROL_ERRORS=str(errors), RITSU_SUITE=name)
            result = subprocess.run(['bash', name], cwd=checks.root, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if errors.exists():
                return 1, result.stdout + errors.read_bytes(), time.monotonic() - start
            return result.returncode, result.stdout, time.monotonic() - start
    environment = dict(checks.environment, VERUS=checks.launcher()) if checks.kind(name) == "script" else checks.environment
    result = subprocess.run(
        checks.command(name), cwd=checks.root, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
    )
    return result.returncode, result.stdout, time.monotonic() - start


def run(checks, names, jobs, fresh=False):
    if not names or jobs < 1:
        raise ValueError("Expected proof roots and a positive job count")
    start, started, failures = time.monotonic(), time.time(), []
    checks.forget()
    waiting = [n for n in names if fresh or not checks.passed(n)]
    if reused := len(names) - len(waiting):
        print(f"{reused} of {len(names)} checks already passed with the same inputs")
    if any(checks.kind(n) == "temporal" for n in waiting):
        checks.temporal()
    # Scripts also run mutation controls. Start them early so that another
    # worker can consume ordinary roots during the longer runs.
    waiting.sort(key=lambda n: checks.kind(n) != "script")
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        runs = {pool.submit(verify, checks, name): name for name in waiting}
        for task in as_completed(runs):
            name = runs[task]
            code, log, elapsed = task.result()
            print(f"Checking {name}", flush=True)
            # Keep results and rejected controls of a pass, and everything of a failure.
            sys.stdout.buffer.write(log if code or checks.kind(name) in {'control', 'kani'} else b"".join(
                line for line in log.splitlines(keepends=True) if re.match(rb"verification results|[A-Z]", line)
            ))
            sys.stdout.buffer.flush()
            print(f"Finished {name} in {elapsed:.2f}s (exit {code})", flush=True)
            if code:
                failures.append(name)
            elif checks.kind(name) != 'control':
                checks.record(name, started)
    print(f"Verified {len(names) - len(failures)}/{len(names)} checks in "
          f"{time.monotonic() - start:.2f}s with {jobs} workers")
    for name in sorted(failures):
        print(f"Failed: {name}. Run it alone with python3 scripts/run-proofs.py {name}", file=sys.stderr)
    return int(bool(failures))


def git(root, *arguments):
    result = subprocess.run(["git", *arguments], cwd=root, stdout=subprocess.PIPE, text=True, check=True)
    return result.stdout.splitlines()


def changed(root, revision):
    if not revision:
        try:
            revision = git(root, "merge-base", "HEAD", "origin/main")[0]
        except subprocess.CalledProcessError:
            raise SystemExit("Cannot find origin/main. Name a revision after --changed")
    # Without rename detection a moved file counts at both of its paths.
    files = git(root, "diff", "--name-only", "--no-renames", revision, "--")
    return set(files) | set(git(root, "ls-files", "--others", "--exclude-standard"))


def control_inputs(checks):
    """The files that each control suite names, and those that they read."""
    sources = {p.relative_to(checks.root).as_posix() for p in checks.root.glob("crates/*/**/*.rs") if "target" not in p.parts}
    found = {}
    for suite, scripts in SUITES.items():
        text = "\n".join((checks.root / s).read_text() for s in scripts if (checks.root / s).is_file())
        tails = set(re.findall(r"(?:src|proofs|temporal|irc11)/[\w/-]+\.rs", text))
        # Some loops name only the stems of the roots that they check.
        for line in re.findall(r"^\s*for \w+ in (.*?);? *(?:do)?$", text, re.M):
            tails |= {f"proofs/{stem}.rs" for stem in line.split()}
        named = {p for p in sources if any(p.endswith("/" + tail) for tail in tails)}
        found[suite] = set(scripts).union(*(inputs(checks.root, name, checks.scanned, include_missing=True) for name in named))
    return found


def suites(checks, files):
    """Control suites that name an affected file or a root that reads one."""
    return [suite for suite, reads in control_inputs(checks).items() if reads & files]


def select(checks, files):
    picked = []
    for name in checks.roots():
        # A deleted include must still select its reader. Hash only existing files.
        reads = checks.inputs(name, include_missing=True)
        if reads is None or reads & files:
            picked.append(name)
    return picked


def main(arguments):
    if arguments[:1] == ["--trace"]:
        with tempfile.TemporaryDirectory() as folder:
            return trace(*arguments[1:], Path(folder))
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("names", nargs="*")
    parser.add_argument("--changed", nargs="?", const="", metavar="REV")
    parser.add_argument("--all", action="store_true")
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--controls", action="store_true")
    parser.add_argument("--weak-verifier", action="store_true", help="print the path of the weak-memory verifier")
    parser.add_argument("--fresh", action="store_true", default=bool(os.getenv("RITSU_PROOF_FRESH")))
    parser.add_argument("-j", "--jobs", type=int, default=int(os.getenv("RITSU_PROOF_JOBS") or os.cpu_count() or 1))
    options = parser.parse_args(arguments)
    if options.weak_verifier:
        print(Checks().weak or "")
        return 0
    if options.controls and options.changed is None:
        parser.error("--controls needs --changed")
    if sum((bool(options.names), options.changed is not None, options.all)) != 1:
        parser.error("name some roots, or use one of --changed and --all")
    checks = Checks()
    if options.fresh:
        checks.environment["RITSU_PROOF_FRESH"] = "1"
    skipped = []
    if options.names:
        names = [Path(os.path.relpath(p, ROOT)).as_posix() for p in options.names]
        if absent := [n for n in names if not (ROOT / n).is_file()]:
            parser.error(f"no such root: {', '.join(absent)}")
        names = list(dict.fromkeys(PROJECTED.get(n, n) for n in names))
    elif options.all:
        names = checks.roots()
    else:
        files = changed(ROOT, options.changed)
        affected = suites(checks, files)
        if options.controls:
            print("\n".join(affected))
            return 0
        names = select(checks, files)
        for suite in affected:
            print(f"Negative controls also read a changed file. The checks before a landing run them if there is time, otherwise CI, or use bash scripts/check.sh {suite}")
    if not checks.weak:
        skipped = [n for n in names if checks.kind(n) == "weak"]
        names = [n for n in names if n not in skipped]
    # The last line, so that nobody reads a pass that left something out.
    notice = f"SKIPPED {len(skipped)} weak-memory roots: no verifier at {WEAK}. See docs/memory.md" if skipped else ""
    if options.list:
        print("\n".join(names))
        result = 0
    elif not names:
        print("No proof reads a changed file")
        result = 0
    else:
        result = run(checks, names, options.jobs, options.fresh)
    if notice:
        print(notice, file=sys.stderr if options.list else sys.stdout)
    return result


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
