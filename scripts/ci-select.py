"""Decide which CI suites a commit can affect and pack them into few jobs.

    python3 scripts/ci-select.py                    print the decision for HEAD
    python3 scripts/ci-select.py --explain REV      suites whose inputs differ from REV
    python3 scripts/ci-select.py --audit SUITE LOG  compare with the files that strace saw
    python3 scripts/ci-select.py --status           macOS and the daily runs, for the summary

Each suite has a key, a hash of its input files, the compilers and this format.
CI records every result under that key, so a suite runs unless exactly the same
inputs already passed. A cancelled run records nothing, and the next one catches
up. A file that no rule knows is an input of every suite. scripts/ci-run.py runs
the suites of one job. See docs/ci.md.
"""
import argparse
import hashlib
import json
import os
import posixpath
from pathlib import Path
import re
import subprocess
import sys
import time
import tomllib
import urllib.parse
import urllib.request

from kani_checks import CASES as KANI_ROOTS, DRIVERS as KANI_INPUTS
from proof_inputs import reached

ROOT = Path(__file__).resolve().parents[1]
# Change this to forget every stored pass.
FORMAT = "2"
# The first part of the name of every record.
RECORD = f"suites-{FORMAT}"
# The Cargo packages that each suite builds, and the crates whose proofs it verifies.
WORKSPACE = "workspace"
CORE = ("ritsu", "verus-async", "verus-memory")
# How many suites of a group share the processors of one job, and what the job needs first.
GROUPS = {
    "quick": (4, ""),
    # One group, because these suites share the stored answers of the verifier.
    "proofs": (3, "verus weak"),
    "kani": (1, "kani"),
    "compiled-memory": (1, ""),
    "miri": (4, "miri"),
    "cargo": (1, "nextest"),
    # Apart from stable, which is the longest job of most pushes.
    "variants": (1, "nextest"),
    "demo": (2, ""),
    "stress": (1, ""),
    "release-stress": (1, "nextest"),
    "counts": (1, "go"),
    "uring": (1, "nextest"),
    "fuzz": (1, "fuzz"),
    "ohm": (1, "ohm"),
    "autobahn": (1, ""),
    "duplex": (1, ""),
    "worker-tcp": (1, ""),
    # Not on Linux
    "windows": (1, ""),
    "macos": (1, ""),
}
# Together the two demo servers take half as many uploads. The complete run gives each the whole machine.
ALONE_IN_FULL = ("demo",)
# builds and proves name the packages and proofs that a suite reads. A suite with watches is long and
# rarely finds anything. Its listed files decide, and the daily complete run covers the rest. minutes are
# the work without the setup of a job. fresh are the minutes if no answer of the verifier is reused.
# Linux estimates based on Checks 52577215511. See docs/ci.md for parallel suites.
ATOMIC_SOURCES = ("crates/ritsu/src", "crates/ritsu-core-proto/src")
ATOMIC_REVIEW = "docs/atomic-accesses.md"
SUITES = {
    "selection": {"group": "quick", "always": True},
    "coverage": {"group": "quick", "always": True},
    "decisions": {"group": "quick", "always": True},
    "shear": {"group": "quick", "always": True},
    "similar": {"group": "quick", "always": True, "scripts": ["scripts/similar.txt"]},
    # The complete run repeats it daily, because new advisories appear without a change here.
    "deny": {"group": "quick", "manifests": True},
    "stable": {"group": "cargo", "builds": [WORKSPACE], "scripts": ["scripts/consumer.rs", "perf/queue_choice.csv"], "minutes": 4.5},
    "features": {"group": "variants", "builds": [WORKSPACE, "perf"], "minutes": 0.8},
    "comparison": {"group": "variants", "builds": ["perf"], "minutes": 0.6},
    "kani": {"group": "kani", "watches": sorted(KANI_ROOTS), "scripts": sorted(KANI_INPUTS), "minutes": 1},
    "runtime-proofs": {"group": "proofs", "proves": True, "minutes": 1.5, "fresh": 2.6},
    "library-proofs": {"group": "proofs", "proves": True, "minutes": 3, "fresh": 2.9},
    "models": {"group": "proofs", "builds": ["crates/ritsu/loom", "crates/verus-memory/loom"], "proves": True, "minutes": 0.8},
    "liveness": {"group": "proofs", "proves": True, "minutes": 0.5, "fresh": 4.2},
    "runtime-controls": {"group": "proofs", "proves": True, "minutes": 0.3, "fresh": 0.5},
    "io-controls": {"group": "proofs", "proves": True, "sources": ("crates/ritsu-http-proto/src",), "minutes": 0.8, "fresh": 5.0},
    "storage-controls": {"group": "proofs", "proves": True, "minutes": 0.3, "fresh": 1.8},
    "weak-even": {"group": "proofs", "proves": True, "minutes": 0.3, "fresh": 0.5},
    "weak-odd": {"group": "proofs", "proves": True, "minutes": 0.3, "fresh": 0.9},
    "uring": {"group": "uring", "builds": ["crates/ritsu"], "minutes": 3.6},
    "miri-proto": {"group": "miri", "builds": ["crates/ritsu-core-proto"], "minutes": 3.5},
    "miri-memory": {"group": "miri", "builds": ["crates/verus-memory"], "minutes": 1.4},
    "miri-tasks": {"group": "miri", "builds": ["crates/ritsu"], "minutes": 5.0},
    "miri-sync": {"group": "miri", "builds": ["crates/ritsu"], "minutes": 2.4},
    "miri-io": {"group": "miri", "builds": ["crates/ritsu", "crates/ritsu-http"], "minutes": 2.0},
    "stress-thread": {"group": "stress", "builds": ["crates/ritsu-stress"], "minutes": 2.5},
    "stress-worker": {"group": "stress", "builds": ["crates/ritsu-stress"], "minutes": 1.9},
    "worker-stress": {"group": "release-stress", "builds": ["crates/ritsu-stress", "crates/ritsu"], "minutes": 3.1},
    "demo-2": {"group": "demo", "builds": ["crates/ritsu-demo"], "minutes": 6.7},
    "demo-4": {"group": "demo", "builds": ["crates/ritsu-demo"], "minutes": 6.7},
    # The new core is an optional dependency there, and this suite does not turn it on.
    "counts": {"group": "counts", "builds": ["perf/baseline"], "without": ["crates/ritsu-core-proto"], "minutes": 4.8,
               "scripts": ["perf/baseline.py", "perf/multicore/client.rs", "perf/multicore/measure.py", "perf/multicore/second.py", "perf/multicore/spread.py", "perf/multicore/test_measure.py"]},
    "fuzz": {"group": "fuzz", "builds": ["fuzz"], "minutes": 3.6},
    "autobahn": {"group": "autobahn", "watches": ["crates/ritsu-ws/", "crates/ritsu-http-proto/"], "minutes": 0.8},
    "duplex": {"group": "duplex", "watches": [
        "crates/ritsu-tls/src/transport.rs", "crates/ritsu-tls/src/stream.rs", "crates/ritsu-tls/src/stream/", "crates/ritsu-tls/src/wire.rs",
        "crates/ritsu-tls/tests/duplex.rs", "crates/ritsu-tls/tests/rhythm.rs"], "minutes": 6.5},
    "worker-tcp": {"group": "worker-tcp", "watches": ["perf/src/bin/worker_tcp.rs", "crates/ritsu/src/io/parked.rs"],
                   "scripts": ["scripts/worker-tcp.py"], "minutes": 3.5},
    # A development compiler. New dependencies break it, not new code.
    "ohm": {"group": "ohm", "manifests": True, "minutes": 2.5},
    "atomic-cuts": {"group": "compiled-memory", "sources": ATOMIC_SOURCES,
                    "scripts": [ATOMIC_REVIEW, "scripts/checkers/install-herd.sh"], "minutes": 0.5},
    "genmc": {"group": "compiled-memory", "sources": (*ATOMIC_SOURCES, "crates/verus-async/src", "crates/verus-memory/src"),
              "scripts": [ATOMIC_REVIEW, "scripts/checkers/genmc.rs", ".github/actions/genmc/action.yml"], "minutes": 0.5},
    "weak-loom": {"group": "compiled-memory", "builds": ["crates/ritsu-core-proto", "crates/ritsu/loom"], "minutes": 1},
    "windows": {"group": "windows", "builds": ["crates/ritsu", "crates/ritsu-compat", "crates/ritsu-core-proto", "crates/verus-async", "crates/verus-memory"], "minutes": 3.5},
    "macos": {"group": "macos", "builds": [WORKSPACE, "perf"], "scripts": ["perf/queue_choice.csv"], "minutes": 6},
}
# Suites whose opened files the complete run compares with their inputs.
AUDITED = [name for name, rule in SUITES.items() if rule["group"] in ("proofs", "miri", "cargo", "variants", "uring", "kani")]
# Leave room for dispatch and tool setup in the six and ten minute budgets.
MINUTES, FULL_MINUTES = 4.5, 7
# Workflows with a daily run whose failure every summary repeats.
DAILY = ("Checks", "Fuzzing", "TLS duplex progress", "macOS readiness", "Deep checks")
# Directories of a crate that only the verifier or a separate Loom crate reads.
PROOFS = ("proofs", "temporal", "irc11")
SEPARATE = (*PROOFS, "loom")
# Cargo compiles these only for the package itself, not for a package that depends on it.
OWN_TARGETS = ("tests", "benches", "examples")
# Helpers for a person. No suite and no workflow starts them, which a test checks.
BY_HAND = ("scripts/same-code.sh",)
# Read by tests at run time, so no include names them.
DATA = {f"crates/ritsu-{name}": ["fuzz/corpus/"] for name in ("compat", "http", "http-proto", "tls", "ws")}
# Prose and recorded measurements. They matter only where a source includes or a script names them.
RECORDS = (".md", ".csv", ".png", ".svg")
# Its table names pages and files only as examples.
EXAMPLES = "scripts/test-ci-select.py"
COMMENT = re.compile(r"^\s*(?://|#(?![!\[])).*$", re.M)
# Kinds of files that a crate may hold. Another kind counts as unknown.
KNOWN = (".rs", ".go", ".txt", ".jsonl", ".stderr", ".proptest-regressions", *RECORDS)
RUNNER = "scripts/run-proofs.py"
WORKFLOWS = {".github/workflows/ci.yml", ".github/workflows/suites.yml"}
# Every suite has a part of its own in this file.
CHECK = "scripts/check.sh"
ALWAYS = {f"scripts/{name}" for name in ("bootstrap.sh", "ci-select.py", "ci-run.py", "test-ci-select.py", "cached-verus.py", "proof_inputs.py")}
CHANNELS = "https://static.rust-lang.org/dist/channel-rust-{}-date.txt"


def git(*arguments):
    return subprocess.run(["git", *arguments], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout


def tree(revision="HEAD"):
    """Every tracked file with its mode and content hash."""
    files = {}
    for entry in filter(None, git("ls-tree", "-r", "-z", "--full-tree", revision).split("\0")):
        head, path = entry.split("\t", 1)
        mode, _, blob = head.split()
        files[path] = f"{mode} {blob}"
    return files


def contents(files):
    """The text of the scripts, manifests and workflows of another commit."""
    # A suite can also list a source file among its scripts.
    listed = {p for rule in SUITES.values() for p in rule.get("scripts", [])}
    names = [p for p in files if p.endswith((".py", ".sh", ".yml", ".toml")) or p in listed]
    request = "".join(f"{files[p].split()[1]}\n" for p in names).encode()
    data = subprocess.run(["git", "cat-file", "--batch"], cwd=ROOT, input=request, stdout=subprocess.PIPE, check=True).stdout
    found, start = {}, 0
    for name in names:
        end = data.index(b"\n", start)
        size = int(data[start:end].split()[2])
        found[name] = data[end + 1:end + 1 + size].decode(errors="replace")
        start = end + 1 + size + 1
    return found


def is_record(path):
    return (path.endswith(RECORDS) or path.split("/")[-1].startswith("LICENSE")
            or path.startswith("perf/") and path.endswith((".txt", ".jsonl")))


class Tree:
    """The files of one commit and which of them each suite reads."""
    def __init__(self, files, read, words=None, root=ROOT, scanned=None, *, historical=False):
        self.historical = historical
        self.files, self.read, self.root = files, read, root
        self.scanned, self.chosen, self.packages = {} if scanned is None else scanned, {}, {}
        # Names used in scripts, by file content, so that trees can share them.
        self.words = {} if words is None else words
        self.assigned = self.known()

    def named(self, path):
        """Names that a script or workflow uses. Lines with only a comment do not count."""
        entry = path, self.files[path]
        if entry not in self.words:
            text = COMMENT.sub("", self.read(path))
            found = {word.rstrip(".") for word in re.findall(r"[\w.-]+", text)}
            # Python imports a module and lists checks without the suffix, and Bash expands {a,b}.sh.
            stems = re.findall(r"^\s*(?:from|import) (\w+)|[\"']([\w-]+)[\"']", text, re.M)
            # Benchmarks use names like "memory" for their columns.
            stems = [a or b for a, b in stems if a or not path.startswith("perf/")] + re.findall(r"[\w-]+", " ".join(re.findall(r"\{([\w,-]+)\}", text)))
            self.words[entry] = found | {f"{stem}{end}" for stem in stems for end in (".py", ".sh")} | {
                f"check-{stem}.py" for stem in stems if not path.startswith("perf/")}
        return self.words[entry]

    def under(self, *folders):
        prefixes = tuple(f.rstrip("/") + "/" for f in folders)
        return {p for p in self.files if p.startswith(prefixes)}

    def reach(self, paths, *, include_missing=False):
        """Files that these sources include, from anywhere."""
        # Windows has to compute the same key, so compare paths with slashes.
        prefix = f"{self.root.as_posix()}/"
        roots = [self.root / path for path in paths if path.endswith(".rs")]
        found = (p.as_posix() for p in reached(roots, self.scanned, include_missing=include_missing))
        return {p[len(prefix):] for p in found if p.startswith(prefix)} & self.files.keys()

    def package(self, folder, itself=True):
        """Sources of one package and the folders of the packages that it names by path.

        For a package that others only depend on, Cargo compiles neither its tests nor what only they need.
        """
        if (folder, itself) not in self.packages:
            below = self.under(folder)
            # A workspace inside the folder is a package of its own.
            nested = [p.rsplit("/", 1)[0] for p in below if p.endswith("/Cargo.lock") and p != f"{folder}/Cargo.lock"]
            # Cargo reads no script, although a crate may keep its proof checks next to the sources.
            own = {p for p in below if not is_record(p) and not p.endswith((".py", ".sh"))} - self.under(*nested, *(f"{folder}/{part}" for part in (*SEPARATE, *(() if itself else OWN_TARGETS))))
            manifest, near = tomllib.loads(self.read(f"{folder}/Cargo.toml")), []
            for table in (manifest, *manifest.get("target", {}).values()):
                for kind in ("dependencies", "build-dependencies", *(("dev-dependencies",) if itself else ())):
                    near += [posixpath.normpath(f"{folder}/{entry['path']}") for entry in table.get(kind, {}).values()
                             if isinstance(entry, dict) and "path" in entry]
            data = self.under(*DATA[folder]) if folder in DATA and itself else set()
            self.packages[folder, itself] = own | self.reach(own) | data, near
        return self.packages[folder, itself]

    def built(self, folders, without=()):
        """Sources of these packages with their tests, and of everything that they depend on."""
        found, seen, queue = set(), set(without), list(folders)
        while queue:
            folder = queue.pop(0)
            if folder not in seen:
                seen.add(folder)
                own, near = self.package(folder, folder in folders)
                found |= own
                queue += near
        return found

    def scripts(self, words):
        """Scripts with these names, and the scripts that those name."""
        found, queue = set(), [words]
        while queue:
            words = queue.pop()
            for path in {p for p in self.files if p.endswith((".py", ".sh"))} - found - ALWAYS - {CHECK}:
                if path.split("/")[-1] in words:
                    found.add(path)
                    names = self.named(path)
                    # check.sh names the shell controls separately for each suite.
                    if path == RUNNER:
                        names = {n for n in names if n.endswith(".py")}
                    # A test loads the script under test and names others as examples.
                    if path.startswith("scripts/test-"):
                        near = {p for p in self.files if p.endswith((".py", ".sh")) and p.split("/")[-1] in names} - ALWAYS - {CHECK}
                        found |= near
                        names = set().union(*(self.named(p) for p in near - {RUNNER}))
                    queue.append(names)
        return found

    def commands(self, suite):
        """The part of check.sh that runs a suite."""
        match = re.search(rf"(?ms)^  (?:[\w-]+\|)*{suite}(?:\|[\w-]+)*\)$(.*?)^    ;;$", self.read(CHECK))
        if match:
            return match[1]
        if self.historical:
            return ""  # The comparison base may predate this suite.
        raise ValueError(f"Missing suite in {CHECK}: {suite}")

    def command_text(self, suite):
        """What check.sh does for a suite, with the lines that every suite shares."""
        return self.read(CHECK).split("\ncase ", 1)[0] + self.commands(suite)

    def called(self, suite):
        text = COMMENT.sub("", self.commands(suite))
        stems = re.findall(r"[\w-]+", " ".join(re.findall(r"\{([\w,-]+)\}", text)))
        # An older commit need not have a script that a rule of today names.
        listed = self.files.keys() & set(SUITES[suite].get("scripts", []))
        words = set(re.findall(r"[\w.-]+", text)) | {f"{stem}.py" for stem in stems}
        # The shell list is explicit. No Python proof roots run in this pool.
        if suite == 'io-controls' and 'run-proofs.py' in words:
            words.remove('run-proofs.py')
            listed.add(RUNNER)
        return self.scripts(words) | listed

    def known(self):
        """Files that some rule assigns to suites or to another workflow. The rest belongs to every suite."""
        folders = {p.rsplit("/", 1)[0] for p in self.files if re.fullmatch(r"(crates/[^/]+|perf|fuzz)/Cargo\.toml", p)}
        found = {p for p in self.under(*folders, "docs") if p.endswith(KNOWN)} | self.under("fuzz/corpus")
        found |= {p for p in self.under("perf") if p.endswith((".py", ".sh"))}
        found |= {p for p in self.files if is_record(p)}
        # A workflow cannot change another one. Its scripts belong to it.
        workflows = {p for p in self.files if re.fullmatch(r"\.github/workflows/[\w-]+\.yml", p)}
        used = [self.called(suite) for suite in SUITES] + [self.scripts(self.named(p)) for p in workflows]
        # A manifest matters to the suites that build a member of the workspace, which the rules below add.
        found |= {p for p in self.files if re.fullmatch(r"crates/[^/]+/Cargo\.toml", p)}
        return (found | (workflows - WORKFLOWS) | {CHECK, *BY_HAND} | (self.files.keys() & KANI_ROOTS.keys())).union(*used) - ALWAYS

    def inputs(self, suite):
        """The files that can change the result of a suite."""
        if suite not in self.chosen:
            rule, scripts = SUITES[suite], self.called(suite)
            if watches := rule.get("watches"):
                if suite == "kani":
                    scripts |= self.reach(self.files.keys() & KANI_ROOTS.keys(), include_missing=True)
                self.chosen[suite] = scripts | {p for p in self.files if p.startswith(tuple(watches)) and not is_record(p)}
                return self.chosen[suite]
            found = (self.files.keys() - self.assigned) | scripts | {
                p for p in self.under(*rule.get("sources", ())) if p.endswith(".rs")}
            members = [p[:-len("/Cargo.toml")] for p in self.files if re.fullmatch(r"crates/[^/]+/Cargo\.toml", p)]
            for folder in rule.get("builds", []):
                found |= self.built(members if folder == WORKSPACE else [folder], rule.get("without", ()))
            if suite == "similar":
                found |= {p for p in self.files if re.fullmatch(r"crates/[^/]+/src/.*\.rs", p)}
            if suite == "stable":
                # test-run-proofs.py audits the Kani harness/control inventory.
                found |= self.reach(self.files.keys() & KANI_ROOTS.keys(), include_missing=True)
                # packages.sh packs whole crates, their proofs too, and compares the licences with these.
                loom = self.under(*(f"{member}/loom" for member in members))
                found |= (self.under("crates") - loom) | (self.files.keys() & {"LICENSE-MIT", "LICENSE-APACHE", "README.md"})
            # Cargo reads the manifest of every workspace member before it builds any.
            if any(f == WORKSPACE or re.fullmatch(r"crates/[^/]+", f) for f in rule.get("builds", [])):
                found |= {f"{member}/Cargo.toml" for member in members}
            if rule.get("manifests"):
                found |= {p for p in self.files if p.endswith("Cargo.toml")}
            if rule.get("proves"):
                found |= self.under(*(f"crates/{crate}/{part}" for crate in CORE for part in ("src", *PROOFS)))
                roots = {p for p in self.files if re.match(r"crates/[^/]+/(?:proofs|temporal|irc11)/", p)}
                found |= roots | self.reach(roots)
            # The shared runner imports the Kani registry even for Verus jobs,
            # but only Kani opens its production sources.
            words = set().union(*(self.named(p) for p in scripts - {"scripts/kani_checks.py"}))
            # Scripts open production files and recorded measurements by name. They mention pages only in messages.
            found |= {p for p in self.files if ("/src/" in p and rule.get("proves") or p.startswith(("perf/", "docs/")) and not p.endswith(".md"))
                      and p.split("/")[-1] in words}
            # For its cache the proof runner follows the modules of each source that a script reads.
            # "lib.rs" is a name in many crates and no script reads one, so do not follow those.
            if suite in ("library-proofs", "runtime-proofs"):
                found |= self.reach(p for p in found if "/src/" in p and not p.endswith("/lib.rs"))
            self.chosen[suite] = found
        return self.chosen[suite]


def key(suite, source, tools):
    lines = [FORMAT, suite, *tools, source.command_text(suite)] + [f"{source.files[path]} {path}" for path in sorted(source.inputs(suite))]
    return hashlib.sha256("\n".join(lines).encode()).hexdigest()[:12]


def toolchains(pause=5):
    """The floating compilers. CI installs whatever these channels name today."""
    dates = {}
    for channel in ("stable", "nightly"):
        for attempt in range(3):
            try:
                dates[channel] = urllib.request.urlopen(CHANNELS.format(channel), timeout=30).read().decode().strip()
                break
            except OSError as error:
                print(f"No date of {channel}: {error}", file=sys.stderr)
                time.sleep(pause)
        else:
            # No earlier result has this date, so every suite runs.
            dates[channel] = f"unknown at {time.time()}"
    return dates


def ask(path, **query):
    """One answer of the GitHub API."""
    request = urllib.request.Request(
        f"{os.environ.get('GITHUB_API_URL', 'https://api.github.com')}/repos/{os.environ['GITHUB_REPOSITORY']}/{path}?"
        + urllib.parse.urlencode(query),
        headers={"Authorization": f"Bearer {os.environ['GITHUB_TOKEN']}", "Accept": "application/vnd.github+json"},
    )
    with urllib.request.urlopen(request, timeout=30) as answer:
        return json.load(answer)


def keys(source):
    """The key of every suite for these files and the compilers of today."""
    dates = toolchains()
    return {
        suite: key(suite, source, [dates["stable"], *([dates["nightly"]] if SUITES[suite]["group"] in ("miri", "fuzz") else [])])
        for suite in SUITES
    }


def record_name(commit, job, results):
    """Name the cache entry that holds the results of one job.

    GitHub lists names but no contents, so the name says everything. A failed suite has an
    exclamation mark in front of it.
    """
    name = "/".join([RECORD, commit[:12], job, *(("" if ok else "!") + f"{suite}={value}" for suite, (ok, value) in results.items())])
    if len(name) > 512 or "," in name:
        raise ValueError(f"GitHub does not accept this name: {name}")
    return name


def parse_record(name):
    parts = name.split("/")
    if parts[0] != RECORD or len(parts) < 4:
        return None
    return {"commit": parts[1], "results": {
        part.lstrip("!").split("=")[0]: (not part.startswith("!"), part.split("=")[1]) for part in parts[3:]}}


def records(enough=lambda found: False):
    """Results of earlier jobs, newest first. Those of another branch or pull request do not count."""
    found, refs = [], ("refs/heads/main", os.environ.get("GITHUB_REF"))
    for page in range(1, 11):
        caches = ask("actions/caches", key=RECORD + "/", per_page=100, page=page, sort="created_at", direction="desc")["actions_caches"]
        found += [{**record, "time": c["created_at"]} for c in caches if c["ref"] in refs and (record := parse_record(c["key"]))]
        if len(caches) < 100 or enough(found):
            break
    return found


def passed(found):
    # Records arrive newest first. A fresh failure supersedes an older pass.
    latest = {}
    for record in found:
        for suite, (ok, value) in record["results"].items():
            latest.setdefault((suite, value), ok)
    return {pair for pair, ok in latest.items() if ok}


def known_passes(wanted):
    """Suites that passed with these keys. Without an answer from GitHub every suite runs."""
    if "GITHUB_TOKEN" not in os.environ:
        return set()
    try:
        done = passed(records(lambda found: set(wanted.items()) <= passed(found)))
    except (OSError, KeyError, ValueError) as error:
        print(f"No answer about earlier results: {error}", file=sys.stderr)
        return set()
    return {suite for suite, value in wanted.items() if (suite, value) in done}


def full_label(wanted):
    # Include the toolchain dates through the suite keys. A SHA alone would outlive a compiler update.
    digest = hashlib.sha256(json.dumps(wanted, sort_keys=True).encode()).hexdigest()
    return f"quick (full {digest})"


def landed(wanted):
    """Only GitHub's successful full dispatch of this exact main commit can cross refs."""
    if os.environ.get("GITHUB_EVENT_NAME") != "push" or os.environ.get("GITHUB_REF") != "refs/heads/main":
        return False
    try:
        sha = os.environ["GITHUB_SHA"]
        runs = ask("actions/workflows/ci.yml/runs", head_sha=sha, event="workflow_dispatch", status="success", per_page=10)
        for run in runs["workflow_runs"]:
            if (run["head_sha"] != sha or run["head_repository"]["full_name"] != os.environ["GITHUB_REPOSITORY"]
                    or run["path"] != ".github/workflows/ci.yml" or run["event"] != "workflow_dispatch"
                    or run["conclusion"] != "success"):
                continue
            jobs = ask(f"actions/runs/{run['id']}/jobs", per_page=100)["jobs"]
            if any(j["name"] == full_label(wanted) and j["conclusion"] == "success" for j in jobs):
                print(f"Full Checks passed for this commit and toolchains in run {run['id']}")
                return True
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(f"No answer about landing: {error}", file=sys.stderr)
    return False


def width(group, full):
    """How many suites of a group run at the same time."""
    return 1 if full and group in ALONE_IN_FULL else GROUPS[group][0]


def pack(suites, full=False):
    """Fill jobs with whole groups, the longest first. The suites of a group share builds and tools."""
    groups, dedicated = {}, []
    for suite in suites:
        # Fresh mutations do not share answers. Give them the whole worker pool.
        # miri-proto runs four interpreters. Beside the other Miri suites it ran out of time.
        if suite == 'kani':
            dedicated.append({'suites': suite, 'needs': 'kani', 'minutes': SUITES[suite]['minutes']})
        elif suite == 'miri-proto' or full and suite == 'io-controls':
            rule = SUITES[suite]
            dedicated.append({'suites': suite, 'needs': 'miri' if suite == 'miri-proto' else 'verus', 'minutes': rule.get('fresh', rule['minutes'])})
        else:
            groups.setdefault(SUITES[suite]["group"], []).append(suite)

    def minutes(name):
        rule = SUITES[name]
        return rule["fresh"] if full and "fresh" in rule else rule.get("minutes", 0)

    packs = []
    for group, names in groups.items():
        if group == "compiled-memory":
            dedicated.extend({"suites": name, "needs": group, "minutes": minutes(name)} for name in names)
            continue
        if full and group in ALONE_IN_FULL:
            packs.extend((minutes(name), group, [name]) for name in names)
            continue
        lanes = [0] * width(group, full)
        if len(lanes) > 1:
            names.sort(key=minutes, reverse=True)
        for name in names:
            lanes[lanes.index(min(lanes))] += minutes(name)
        packs.append((max(lanes), group, names))
    jobs, limit = [], FULL_MINUTES if full else MINUTES
    for cost, group, names in sorted(packs, key=lambda p: -p[0]):
        for job in jobs:
            # Keep counts on its own runner so tracing does not contend with other suites.
            if group != "counts" and "counts" not in job["suites"] and job["minutes"] + cost <= limit:
                break
        else:
            jobs.append(job := {"minutes": 0, "suites": [], "needs": set()})
        job["minutes"] += cost
        job["suites"] += names
        job["needs"] |= set(GROUPS[group][1].split())
    return dedicated + [{"suites": " ".join(j["suites"]), "needs": " ".join(sorted(j["needs"])), "minutes": round(j["minutes"], 1)} for j in jobs]


def audit(source, suite, log):
    """Tracked files that a suite opened although they are not among its inputs."""
    opened = {os.path.normpath(p) for p in re.findall(r"= \d+<([^>]+)>", log)}
    tracked = {os.path.relpath(p, source.root) for p in opened if p.startswith(f"{source.root}/")} & source.files.keys()
    return sorted(tracked - source.inputs(suite) - ALWAYS - {CHECK}), len(tracked)


def since(suite, commits, results):
    """The last commit that passed a suite and the first that failed after it. Newest commit first."""
    bad = None
    for commit in commits:
        outcome = [r[suite][0] for r in results.get(commit[:12], []) if suite in r]
        if any(outcome):
            return commit, bad
        if outcome:
            bad = commit
    return None, bad


def red(source, suites):
    """Say since when suites fail and which commits changed their inputs then."""
    commits, results = git("rev-list", "-n", "400", "HEAD").split(), {}
    for record in records():
        results.setdefault(record["commit"], []).append(record["results"])
    lines = []
    for suite in suites:
        good, bad = since(suite, commits, results)
        first = bad or commits[0]
        lines.append(f"### {suite} fails since {first[:8]}\n")
        if not good:
            lines.append("No recorded pass before.\n")
            continue
        lines.append(f"It last passed at {good[:8]}. These commits changed its inputs in between:\n")
        for commit in git("log", "--format=%h\t%an: %s", f"{good}..{first}").splitlines():
            number, text = commit.split("\t", 1)
            changed = git("diff-tree", "--root", "--no-commit-id", "--name-only", "-r", "-m", number).splitlines()
            if hits := sorted(set(changed) & source.inputs(suite)):
                more = f" and {len(hits) - 1} more" if len(hits) > 1 else ""
                lines.append(f"- {number} {text} ({hits[0]}{more})")
        lines.append("")
    return "\n".join(lines)


def macos_state(value, found):
    """What is known about these files on macOS, newest record first."""
    runs = [(r["commit"], r["time"], *r["results"]["macos"]) for r in found if "macos" in r["results"]]
    if ("macos", value) in passed(found):
        return "macOS passed with these files.", True
    text = "macOS has not passed with these files. It runs once a day and for changes of its own code."
    if any(seen == value for *_, seen in runs):
        text = "macOS fails with these files."
    last = next((f" The last pass was {commit} at {time[:16]} UTC." for commit, time, ok, _ in runs if ok), "")
    return text + last, False


def failed_daily(runs):
    """Workflows whose newest finished daily or requested run did not pass. Newest run first.

    A cancelled run gave no verdict, so the pass before it says nothing about that day."""
    latest = {}
    for run in sorted(runs, key=lambda r: r["created_at"], reverse=True):
        if run["name"] in DAILY and run["head_branch"] == "main" and run["conclusion"] in ("success", "failure", "timed_out", "cancelled"):
            latest.setdefault(run["name"], run)
    return [run for run in latest.values() if run["conclusion"] != "success"]


def status(value):
    """Lines for the summary of a commit about everything that this commit does not wait for."""
    text, fine = macos_state(value, records())
    lines = [f"- {text}"]
    print(f"::{'notice' if fine else 'warning'} title=macOS::{text}")
    runs = [r for event in ("schedule", "workflow_dispatch") for r in ask("actions/runs", event=event, branch="main", per_page=50)["workflow_runs"]]
    for run in failed_daily(runs):
        result = "ended without a verdict" if run["conclusion"] == "cancelled" else "failed"
        message = f"The daily run of {run['name']} {result} at {run['head_sha'][:8]}: {run['html_url']}"
        print(f"::error title=Daily run did not pass::{message}")
        lines.append(f"- {message}")
    return "\n".join(lines) + "\n"


def api_changed(paths):
    crates = ("ritsu", "ritsu-http-proto", "ritsu-http", "ritsu-tls", "ritsu-ws", "ritsu-compat",
              "ritsu-macros", "verus-async", "verus-memory")
    prefixes = tuple(f"crates/{name}/" for name in crates)
    return any(p.startswith(prefixes) or p in ("Cargo.toml", "Cargo.lock", "scripts/api-diff.py", ".github/workflows/ci.yml")
               for p in paths)


def main(arguments):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--full", action="store_true", help="run every suite, whatever passed before")
    parser.add_argument("--explain", metavar="REV")
    parser.add_argument("--audit", nargs=2, metavar=("SUITE", "LOG"))
    parser.add_argument("--status", action="store_true")
    options = parser.parse_args(arguments)
    source = Tree(tree(), lambda path: (ROOT / path).read_text(errors="replace"))
    if options.audit:
        missing, count = audit(source, options.audit[0], Path(options.audit[1]).read_text(errors="replace"))
        print(f"{options.audit[0]} opened {count} tracked files. Missing in its inputs: {len(missing)}", *missing, sep="\n  ")
        return int(bool(missing) or not count)
    if options.explain:
        files, old = source.files, tree(options.explain)
        gone = Tree(old, contents(old).get, historical=True)
        moved = {p for p in files.keys() | old.keys() if files.get(p) != old.get(p)}
        for suite in SUITES:
            reads = source.inputs(suite)
            hits = sorted(p for p in moved if p in reads or p in gone.inputs(suite))
            if source.command_text(suite) != gone.command_text(suite):
                hits.append(f"its part of {CHECK}")
            print(f"{suite}: {len(hits)} changed inputs" + "".join(f"\n  {p}" for p in hits[:5]))
        return 0
    wanted = keys(source)
    if options.status:
        summary = status(wanted["macos"])
    else:
        same = known_passes(wanted)
        if not options.full and not options.audit and landed(wanted):
            same.update(wanted.keys() - {"macos"})
        chosen = [s for s, rule in SUITES.items() if options.full or rule.get("always") or s not in same]
        jobs = pack([s for s in chosen if SUITES[s]["group"] not in ("quick", "windows", "macos")], options.full)
        rows = [f"| {s} | {'run' if s in chosen else 'skip'} | {'same inputs passed' if s in same else 'no pass with these inputs'} |"
                for s in SUITES if s != "macos"]
        summary = "\n".join(["| Suite | Decision | Reason |", "| --- | --- | --- |", *rows, "", f"Jobs: {len(jobs)}"]) + "\n"
        if output := os.environ.get("GITHUB_OUTPUT"):
            with open(output, "a") as file:
                print("label=" + (full_label(wanted) if options.full else "quick"), file=file)
                print("jobs=" + json.dumps(jobs), file=file)
                print("quick=" + " ".join(s for s in chosen if SUITES[s]["group"] == "quick"), file=file)
                print("windows=" + ("windows" if "windows" in chosen else ""), file=file)
                print("wanted=" + str(bool(jobs) or "windows" in chosen).lower(), file=file)
                # A comparison is about two commits, not a cached pass of one tree.
                if base := os.environ.get("API_BASE"):
                    # A multi-commit push can exceed the shallow checkout. Run if in doubt.
                    compare = base not in git("show", "-s", "--format=%P", "HEAD").split() or api_changed(
                        git("diff", "--no-renames", "--name-only", "-z", base, "HEAD").split("\0"))
                    print("api=" + str(compare).lower(), file=file)
        print(*(f"{j['minutes']:5} min  {j['suites']}  [{j['needs']}]" for j in jobs), sep="\n")
    print(summary)
    if page := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(page, "a") as file:
            file.write(summary)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
