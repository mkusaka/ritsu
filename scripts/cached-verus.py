"""Run Verus, or repeat the stored answer for exactly the same input.

    python3 scripts/cached-verus.py --install VERUS   print a launcher to use as VERUS
    python3 scripts/cached-verus.py VERUS ARGUMENTS   what the launcher runs

Negative controls start the verifier hundreds of times on mutated copies. The
scripts still make every copy and check every message. Only the verifier is
skipped, if the options, the verifier and all files that it reads are the same.
Rejections are stored like passes. The files come from a scan. The compiler
lists what it really read, and an answer is stored only if the scan had it all.
See docs/ci.md.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile
import time

from proof_inputs import reached, shared, verifier_identity

ROOT = Path(__file__).resolve().parents[1]
STORE = shared(ROOT) / ".tools/proof-cache/verus"
# Change this to forget every stored answer.
FORMAT = "1"
# Options with and without a value that cannot change anything but the answer.
VALUES = {"--verify-function", "--verify-only-module", "--verify-module", "--cfg", "--multiple-errors", "--crate-name", "--rlimit", "--triggers-mode"}
FLAGS = {"--verify-root", "--compile", "--crate-type=lib"}
FILES = {"--extern", "--import"}
OUTPUTS = {"--export", "--out-dir"}
# Names from mktemp and Python's tempfile. They differ in every run.
SCRATCH = re.compile(r"(?:tmp[a-z0-9_]{8}|[\w-]+\.[A-Za-z0-9]{8,10})")
# These depend on the machine and not only on the input.
UNSTABLE = (b"rlimit", b"resource limit", b"timed out", b"panicked at", b"out of memory", b"os error")


class Uncacheable(Exception):
    pass


def parse(arguments):
    """The root and the files named by options, or Uncacheable for anything unknown."""
    roots, libraries, outputs, rest = [], [], {}, iter(arguments)
    for argument in rest:
        if argument in FLAGS:
            continue
        if argument in VALUES | FILES | OUTPUTS:
            value = next(rest, None)
            if value is None:
                raise Uncacheable(f"{argument} has no value")
            if argument in FILES:
                libraries.append(value.split("=", 1)[-1])
            elif argument in OUTPUTS:
                outputs[argument] = value
            elif argument == "--crate-name":
                outputs[argument] = value
        elif argument.startswith("-"):
            raise Uncacheable(f"unknown option {argument}")
        else:
            roots.append(argument)
    if len(roots) != 1 or not roots[0].endswith(".rs"):
        raise Uncacheable("expected one root")
    written = []
    if "--compile" in arguments:
        if not {"--export", "--out-dir", "--crate-name"} <= outputs.keys() or "--crate-type=lib" not in arguments:
            raise Uncacheable("only library builds with named outputs")
        written = [outputs["--export"], f"{outputs['--out-dir']}/lib{outputs['--crate-name']}.rlib"]
    elif outputs.keys() & OUTPUTS:
        raise Uncacheable("outputs without --compile")
    return roots[0], libraries, written


class Names:
    """Replace the checkout and scratch directories, which differ between runs."""
    def __init__(self, paths):
        scratch = []
        for path in paths:
            parts = Path(os.path.abspath(path)).parent.parts
            base = [i for i, part in enumerate(parts) if part in (".tools", Path(tempfile.gettempdir()).name)]
            new = [p for p in parts[base[-1] + 1:] if SCRATCH.fullmatch(p)] if base else []
            scratch += [name for name in new if name not in scratch]
        self.pairs = [(str(ROOT), "<root>")] + [(name, f"<scratch{i}>") for i, name in enumerate(scratch)]

    def hide(self, data):
        for old, new in self.pairs:
            data = data.replace(old.encode(), new.encode())
        return data

    def show(self, data):
        for old, new in reversed(self.pairs):
            data = data.replace(new.encode(), old.encode())
        return data


def identity(verifier):
    folder = Path(verifier).resolve().parent
    if not (folder / "vstd.vir").is_file() or not os.access(verifier, os.X_OK):
        raise Uncacheable(f"no Verus release at {verifier}")
    return verifier_identity(verifier, os.environ)


def key(verifier, arguments, root, libraries, files, names):
    lines = [FORMAT, identity(verifier)]
    lines += [names.hide(a.encode()).decode() for a in (os.getcwd(), *arguments)]
    lines += [hashlib.sha256(Path(p).read_bytes()).hexdigest() for p in libraries]
    lines += sorted(
        f"{names.hide(str(p).encode()).decode()} {hashlib.sha256(names.hide(p.read_bytes())).hexdigest()}" for p in files
    )
    return hashlib.sha256("\n".join(lines).encode()).hexdigest()


def listed(path):
    """Files and variables that the compiler reports as inputs."""
    lines = path.read_text().splitlines()
    files = shlex.split(lines[0].split(": ", 1)[1]) if ": " in lines[0] else []
    variables = {line.split(":", 1)[1].split("=")[0] for line in lines if line.startswith("# env-dep:")}
    return {Path(os.path.abspath(f)) for f in files}, variables - {"VERUSDOC"}


def write(path, data, *, executable=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as file:
        file.write(data)
        if executable:
            os.fchmod(file.fileno(), 0o755)
    os.replace(file.name, path)


def note(word, arguments):
    if log := os.environ.get("RITSU_VERUS_LOG"):
        with open(log, "a") as file:
            file.write(f"{word}\t{' '.join(arguments)}\n")


def report_inputs(files):
    if folder := os.environ.get('RITSU_PROOF_INPUTS'):
        # Report while a generated root and its symlinks still exist.
        paths = sorted({str(Path(f).resolve()) for f in files}) if files is not None else None
        (Path(folder) / f'{os.getpid()}.json').write_text(json.dumps(paths))


def undecided(code, text):
    """Whether a control ended without a verdict of the solver."""
    # After a failed obligation the verifier looks for more errors in the same body
    # and may run out there. That does not take back the first one.
    text = text.lower()
    exhausted = [line for line in text.splitlines() if b"resource limit (rlimit) exceeded" in line]
    failed = [line for line in text.splitlines() if line.startswith(b"error")
              and line not in exhausted and b"aborting due to" not in line]
    if failed:
        for line in exhausted:
            text = text.replace(line, b"")
    return code not in (0, 1) or any(word in text for word in UNSTABLE)


def replay(code, out, err):
    if (errors := os.getenv('RITSU_CONTROL_ERRORS')) and undecided(code, out + err):
        with open(errors, 'ab') as log:
            log.write(b'Unstable control result:\n' + out + err)
    for stream, data in ((sys.stdout, out), (sys.stderr, err)):
        stream.buffer.write(data)
        stream.buffer.flush()
    return code


def run(verifier, arguments):
    try:
        root, libraries, written = parse(arguments)
        names, started = Names([root, *libraries, *written]), time.time()
        files = reached([os.path.abspath(root)], {})
        if not files:
            raise Uncacheable("the root does not exist")
        place = STORE / key(verifier, arguments, root, libraries, files, names)
    except (Uncacheable, OSError) as error:
        note(f"direct ({error})", arguments)
        report_inputs(None)
        result = subprocess.run([verifier, *arguments], capture_output=True)
        return replay(result.returncode, result.stdout, result.stderr)
    if not os.environ.get("RITSU_PROOF_FRESH") and (place / "answer.json").is_file():
        answer = json.loads((place / "answer.json").read_text())
        for index, output in enumerate(written):
            write(Path(output), (place / str(index)).read_bytes())
        os.utime(place)
        note("reused", arguments)
        report_inputs(files.union(libraries))
        return replay(answer['code'], *(names.show(answer[k].encode('utf-8', 'surrogateescape')) for k in ('out', 'err')))
    with tempfile.TemporaryDirectory() as folder:
        report = Path(folder) / "inputs.d"
        emit = f"--emit=dep-info={report}" + (",link" if written else "")
        result = subprocess.run([verifier, *arguments, emit], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        replay(result.returncode, result.stdout, result.stderr)
        read, variables = listed(report) if report.is_file() else (set(), set())
        report_inputs(files.union(read, libraries) if read and not variables else None)
        reason = None
        if result.returncode not in (0, 1) or (result.returncode and written):
            reason = f"exit {result.returncode}"
        elif any(word in (result.stdout + result.stderr).lower() for word in UNSTABLE):
            reason = "the answer may depend on the machine"
        elif not report.is_file():
            reason = "the compiler listed no inputs"
        else:
            if missing := {Path(os.path.normpath(p)) for p in read} - files:
                reason = f"the scan missed {sorted(map(str, missing))[:3]}"
            elif variables:
                reason = f"it read {sorted(variables)}"
            elif any(p.stat().st_mtime > started for p in files):
                reason = "an input changed meanwhile"
    note(f"not stored ({reason})" if reason else "stored", arguments)
    if reason is None:
        for index, output in enumerate(written):
            write(place / str(index), Path(output).read_bytes())
        text = lambda data: names.hide(data).decode("utf-8", "surrogateescape")
        write(place / "answer.json", json.dumps(
            {"code": result.returncode, "out": text(result.stdout), "err": text(result.stderr)}).encode())
    return result.returncode


def install(verifier):
    """Make a launcher next to links to the release, so that it looks like one."""
    real = Path(os.path.abspath(verifier))
    if (real.parent / "real").is_symlink() or not real.is_file():
        return str(verifier)
    folder = ROOT / ".tools/cached-verus" / hashlib.sha256(str(real).encode()).hexdigest()[:12]
    folder.mkdir(parents=True, exist_ok=True)
    for name, target in [("real", real), *((n, real.parent / n) for n in ("version.json", "version.txt", "vstd.vir", "z3"))]:
        if target.is_file() and not (folder / name).is_symlink():
            try:
                (folder / name).symlink_to(target)
            except FileExistsError:
                pass
    command = " ".join(shlex.quote(str(p)) for p in (sys.executable, Path(__file__).resolve(), real))
    write(folder / "verus", f'#!/bin/sh\nexec {command} "$@"\n'.encode(), executable=True)
    return str(folder / "verus")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--install"] and len(sys.argv) == 3:
        print(install(sys.argv[2]))
    elif len(sys.argv) > 2:
        events = os.getenv("RITSU_VERUS_EVENTS")
        start = time.monotonic()
        if events:
            with open(events, "a") as log:
                args = ' '.join(Path(arg).name for arg in sys.argv[2:])
                log.write(f"{os.getpid()} start {os.environ['RITSU_SUITE']} {args}\n")
        code = run(sys.argv[1], sys.argv[2:])
        if events:
            with open(events, "a") as log:
                log.write(f"{os.getpid()} end {time.monotonic() - start:.3f} {code}\n")
        sys.exit(code)
    else:
        sys.exit(__doc__)
