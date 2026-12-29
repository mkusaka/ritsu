"""Run the slow checks of a branch before it asks for the lock of main.

    python3 scripts/landing.py [BASE]             run what the commits since BASE can affect
    python3 scripts/landing.py --pending [BASE]   only name what must still pass. Exit code 3 if anything

BASE defaults to origin/main. Each check runs only if a file that it reads has changed:

1. The tests, examples and doc examples of the suite stable: of the changed packages first, then of
   those that build on them. Then the Loom tests. All of them have to pass, and the first failure
   ends the run.
2. Suites that put wrong rules into proofs must pass when their scripts or named inputs change,
   or a possible input disappears. The others get three minutes together, and what is not
   finished then is left to CI. All of them are if the machine has too much to do already. The verifier's answers are stored, so the next try gets further.
   Only one branch at a time does this on a machine.

scripts/ci-select.py knows the files. A pass is stored under a hash of their contents, the command
and the compiler, for all worktrees of a repository. So nothing runs twice, and after a rebase only
that runs again whose files the new commits of main have changed. The last line names what is left
to CI.
"""
import argparse
import fcntl
import hashlib
import os
from pathlib import Path
import re
import runpy
import shlex
import shutil
import signal
import subprocess
import sys
import time
import tomllib

from proof_inputs import shared

ROOT = Path(__file__).resolve().parents[1]
STORE = shared(ROOT) / ".tools/landing"
# These put wrong rules into proofs, which rarely depend on a change of ordinary code.
HEAVY = ("liveness", "runtime-controls", "io-controls", "storage-controls", "weak-even", "weak-odd")
# Seconds for all of them, with the time that another branch keeps their lock.
BUDGET = 180
# They start hundreds of small programs one after another. With more than this many threads for each
# processor every one of those waits, and CI needs less than a minute with stored answers.
LOAD = 5
# They change every package.
EVERYWHERE = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml")
# Free space in GB below which no check starts, and how many minutes to wait for it.
FREE, MINUTES = 25, 30


def commands(text):
    """The lines of a suite that run tests, examples or programs, once for each value of a loop."""
    found, loop = [], None
    for line in map(str.strip, text.splitlines()):
        if start := re.fullmatch(r"for (\w+) in ([\w. -]+); do", line):
            loop = start[1], start[2].split()
        elif line == "done":
            loop = None
        elif re.match(r"cargo \+\S+ (?:nextest run|test|run) ", line):
            name, values = loop or ("", [""])
            found += [re.sub(rf"\$(?:{name}\b|\{{{name}\}})", value, line) if loop else line for value in values]
    if unknown := [line for line in found if "$" in line]:
        raise SystemExit(f"scripts/landing.py cannot read this line of the suite stable: {unknown[0]}")
    return found


def narrow(command, affected, libraries):
    """The same command for the affected packages only, and those packages. None if there is none."""
    words = shlex.split(command)
    if "--workspace" not in words:
        named = [words[i + 1] for i, word in enumerate(words[:-1]) if word == "-p"]
        return (words, named) if set(named) & affected else None
    kept, excluded, rest = [], set(), iter(words)
    for word in rest:
        if word == "--exclude":
            excluded.add(next(rest))
        elif word != "--workspace":
            kept.append(word)
    chosen = sorted(affected - excluded & affected if "--doc" not in kept else affected & libraries - excluded)
    if not chosen:
        return None
    result, rest = [], iter(kept)
    for word in rest:
        if word == "--features":
            # Cargo refuses a feature of a package that is not selected.
            names = [n for n in next(rest).split(",") if "/" not in n or n.split("/")[0] in chosen]
            result += ["--features", ",".join(names)] if names else []
        else:
            result.append(word)
    if "nextest" in result:
        result.extend(["--no-tests=pass", "--config-file", "scripts/landing-nextest.toml"])
    return result + [part for name in chosen for part in ("-p", name)], chosen


class Branch:
    """What the commits since a base can affect."""
    def __init__(self, base, rules=None):
        self.rules = rules or runpy.run_path(str(ROOT / "scripts/ci-select.py"))
        tree, contents, Tree = self.rules["tree"], self.rules["contents"], self.rules["Tree"]
        # Before the branch, and not what main has got since
        base = subprocess.run(["git", "merge-base", base, "HEAD"], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()
        files, before = tree(), tree(base)
        self.new = Tree(files, lambda path: (ROOT / path).read_text(errors="replace"))
        self.old = Tree(before, contents(before).get, historical=True)
        self.moved = {p for p in files.keys() | before.keys() if files.get(p) != before.get(p)}
        self.compiler = subprocess.run(["rustc", "+stable", "-Vv"], stdout=subprocess.PIPE, text=True, check=True).stdout

    def members(self, tree):
        """Name and folder of each package in the workspace."""
        folders = [p.rsplit("/", 1)[0] for p in tree.files if re.fullmatch(r"crates/[^/]+/Cargo\.toml", p)]
        return {tomllib.loads(tree.read(f"{f}/Cargo.toml"))["package"]["name"]: f for f in folders}

    def changed(self):
        """Packages with a changed file, also one that they include from elsewhere."""
        now, before = self.members(self.new), self.members(self.old)
        return {name for name, folder in now.items() if self.moved & (
            self.new.package(folder)[0] | (self.old.package(before[name])[0] if name in before else set()))}

    def affected(self):
        """The same, and those that build on them."""
        now, before = self.members(self.new), self.members(self.old)
        if self.moved & set(EVERYWHERE):
            return set(now)
        return {name for name, folder in now.items() if self.moved & (
            self.new.built([folder]) | (self.old.built([before[name]]) if name in before else set()))}

    def reads(self, suite):
        """Whether the result of a suite can have changed."""
        return bool(self.moved & (self.new.inputs(suite) | self.old.inputs(suite))) or (
            self.new.command_text(suite) != self.old.command_text(suite))

    def suite(self, name, *tools):
        return name, ["bash", "scripts/check.sh", name], self.rules["key"](name, self.new, [self.compiler, *tools])

    def checks(self):
        """Name, command and key of everything that has to pass, in this order."""
        folders, affected = self.members(self.new), self.affected()
        libraries, changed = {n for n, f in folders.items() if f"{f}/src/lib.rs" in self.new.files}, self.changed() & affected
        found = []
        for packages in (changed, affected - changed):
            for command in commands(self.new.commands("stable")):
                if chosen := narrow(command, packages, libraries):
                    words, names = chosen
                    files = self.new.built([folders[name] for name in names]) | self.new.files.keys() & set(EVERYWHERE)
                    lines = [*words, self.compiler, *(f"{self.new.files[p]} {p}" for p in sorted(files))]
                    found.append((shlex.join(words), words, hashlib.sha256("\n".join(lines).encode()).hexdigest()))
        return found + [self.suite("models")] * self.reads("models")

    def heavy(self, *verifiers):
        """The affected suites with wrong rules."""
        return [self.suite(name, *verifiers) for name in HEAVY if self.reads(name)]

    def required(self, name):
        """Don't defer a control whose own inputs changed, even on a busy host."""
        if self.new.command_text(name) != self.old.command_text(name):
            return True
        # A script can construct a path from variables. On deletion (including
        # a move), use the full old input set rather than guessing its spelling.
        if (self.old.inputs(name) - self.new.files.keys()) & self.moved:
            return True
        for tree in (self.old, self.new):
            scripts = tree.called(name)
            if scripts & self.moved:
                return True
            # Include stems for shell lists such as {channel,wait_queue}.rs.
            names = {part for p in self.moved & tree.inputs(name)
                     for part in (Path(p).name, Path(p).stem)}
            if any(names & tree.named(script) for script in scripts):
                return True
        return False

    def left(self):
        """Affected suites that only CI runs. A push runs the quick ones."""
        rules = self.rules["SUITES"]
        own = {"stable", "models", *HEAVY, "runtime-proofs", "library-proofs"}
        return [s for s, rule in rules.items() if s not in own and rule["group"] != "quick" and self.reads(s)]


def free():
    return shutil.disk_usage(ROOT).free / 2**30


def has_room(measure=free, pause=time.sleep):
    """Wait until enough space is free. False if that takes too long."""
    for minute in range(MINUTES + 1):
        if (space := measure()) >= FREE:
            return True
        if minute < MINUTES:
            print(f"Waiting for space: {space:.0f} GB are free and {FREE} are needed. Minute {minute + 1} of {MINUTES}", flush=True)
            pause(60)
    return False


def forget():
    """Drop outputs of failures after a day, and passes that nobody has made for a month."""
    for path in (p for p in STORE.iterdir() if p.suffix not in (".lock", ".seconds")):
        if time.time() - path.stat().st_mtime > 86400 * (1 if path.suffix == ".log" else 30):
            path.unlink(missing_ok=True)


def state():
    """The commit and whether a tracked or new file differs from it."""
    return tuple(subprocess.run(["git", *words], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout
                 for words in (["rev-parse", "HEAD"], ["status", "--porcelain"]))


def execute(command, environment, output, seconds):
    """The exit code, or None if the time was over."""
    process = subprocess.Popen(command, cwd=ROOT, env=environment, stdin=subprocess.DEVNULL, stdout=output,
                               stderr=subprocess.STDOUT, start_new_session=True)
    for limit, stop in ((seconds, signal.SIGTERM), (10, signal.SIGKILL), (None, None)):
        try:
            code = process.wait(limit)
            return code if stop == signal.SIGTERM else None
        except subprocess.TimeoutExpired:
            # Its scripts remove their scratch directories when they are asked to end.
            os.killpg(process.pid, stop)


def run(name, command, key, environment, seconds=None):
    """Run one check and store its pass. Returns whether it passed, or None if the time was over."""
    if not has_room():
        print(f"STOPPED before {name}: less than {FREE} GB were free for {MINUTES} minutes", flush=True)
        return False
    log, start = STORE / f"{key[:16]}-{os.getpid()}.log", time.monotonic()
    with log.open("wb") as output:
        code = execute(command, environment, output, seconds)
    spent = time.monotonic() - start
    print(f"{ {0: 'passed', None: 'stopped'}.get(code, 'FAILED')} after {spent:.0f} s: {name}", flush=True)
    if code or (code is None and name not in HEAVY):
        print("\n".join(log.read_text(errors="replace").splitlines()[-30:]) + f"\nThe whole output is in {log}", flush=True)
        return False
    log.unlink()
    if code is None:
        return None
    (STORE / key).write_text(name + "\n")
    if name in HEAVY:
        (STORE / f"{name}.seconds").write_text(f"{spent:.0f}")
    return True


def seconds(name):
    """How long a suite took at its last pass here."""
    try:
        return int((STORE / f"{name}.seconds").read_text())
    except (OSError, ValueError):
        return BUDGET


def alone(until, clock=time.monotonic, pause=time.sleep):
    """The lock for the heavy suites, or None if another branch keeps it too long. It ends with the process."""
    file = (STORE / "heavy.lock").open("w")
    while True:
        try:
            fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return file
        except BlockingIOError:
            if clock() >= until:
                file.close()
                return None
            pause(5)


def main(arguments):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("base", nargs="?", default="origin/main")
    parser.add_argument("--pending", action="store_true")
    options = parser.parse_args(arguments)
    commit, dirty = state()
    if dirty:
        raise SystemExit(f"Commit first, because the checks read the files of the commit:\n{dirty}")
    branch = Branch(options.base)
    proofs = runpy.run_path(str(ROOT / "scripts/run-proofs.py"))["Checks"]()
    heavy = branch.heavy(proofs.version(proofs.verus), proofs.weak and proofs.version(proofs.weak) or "none")
    required = [check for check in heavy if branch.required(check[0])]
    every = branch.checks() + required
    waiting = [check for check in every if not (STORE / check[2]).is_file()]
    if options.pending:
        print("\n".join(name for name, *_ in waiting) or "Every check that has to pass has passed with these files")
        return 3 if waiting else 0
    STORE.mkdir(parents=True, exist_ok=True)
    forget()
    left = branch.left()
    print(f"{len(every)} checks have to pass, and {len(every) - len(waiting)} did with the same files", flush=True)
    target = ROOT / "target"
    environment = {"CARGO_BUILD_JOBS": "4", "CARGO_INCREMENTAL": "0", **os.environ, "VERUS": proofs.verus,
                   "CARGO_TARGET_DIR": str(target), "RITSU_MEMORY_TARGET_DIR": str(target / "memory")}
    # The others would skip the weak suites, or repeat them, if they saw this.
    environment.pop("IRC11_VERUS", None)
    passes = []

    def passed(check, *rest):
        result = run(*check, environment, *rest)
        if state() != (commit, dirty):
            for key in (*passes, check[2]):
                (STORE / key).unlink(missing_ok=True)
            raise SystemExit("Files changed while the checks ran, so nothing counts")
        passes.append(check[2])
        return result

    # Include compilation on a loaded host. Bound doc tests, examples and Loom
    # too: only nextest has a separate deadline for each individual test.
    lock = None
    for check in waiting:
        if check in required and lock is None:
            lock = alone(time.monotonic() + 45 * 60)
            if lock is None:
                raise SystemExit('Timed out waiting for the control suite lock')
        if check[0].startswith('weak-'):
            if not proofs.weak:
                raise SystemExit('Required weak verifier missing, see docs/memory.md')
            environment['IRC11_VERUS'] = proofs.weak
        if not passed(check, 45 * 60):
            return 1
    until = time.monotonic() + BUDGET
    heavy = [c for c in heavy if not (STORE / c[2]).is_file()]
    load = os.getloadavg()[0] / (os.cpu_count() or 1)
    if heavy and load > LOAD:
        left += [f"{name} (load {load:.0f} for each processor)" for name, *_ in heavy]
        heavy = []
    asked = time.monotonic()
    if heavy and lock is None:
        lock = alone(until)
    if heavy:
        print(f"waited {time.monotonic() - asked:.0f} s for the place of the heavy suites", flush=True)
    for check in sorted(heavy, key=lambda c: seconds(c[0])):
        name, rest = check[0], until - time.monotonic()
        if name.startswith("weak-") and not proofs.weak:
            left.append(f"{name} (no verifier, see docs/memory.md)")
            continue
        if lock is None or rest <= 0:
            left.append(f"{name} (no time)")
            continue
        environment.pop("IRC11_VERUS", None)
        if name.startswith("weak-"):
            environment["IRC11_VERUS"] = proofs.weak
        result = passed(check, rest)
        if result is False:
            return 1
        if result is None:
            left.append(f"{name} (not finished)")
    print(f"Left to CI: {', '.join(left)}" if left else "Nothing is left to CI")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
