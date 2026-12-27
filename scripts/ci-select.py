"""Decide which CI suites a commit can affect.

    python3 scripts/ci-select.py [--full]           print the decision for HEAD
    python3 scripts/ci-select.py --explain REV      suites whose inputs differ from REV

Each suite has a key, a hash of its input files, the compilers and this format.
CI stores a pass under that key, so a suite runs unless exactly the same inputs
already passed. A cancelled run stores nothing, and the next one catches up. A
file that no rule knows is an input of every suite. See docs/ci.md.

    python3 scripts/ci-select.py --audit SUITE LOG  compare with the files that strace saw
    python3 scripts/ci-select.py --red SUITE...     since when these suites fail on main
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib
import urllib.parse
import urllib.request

from proof_inputs import reached

ROOT = Path(__file__).resolve().parents[1]
# Change this to forget every stored pass.
FORMAT = "1"
# The Cargo packages that each suite builds, and the crates whose proofs it verifies.
WORKSPACE = "workspace"
CORE = ("ritsu", "verus-async", "verus-memory")
SUITES = {
    "stable": {"builds": [WORKSPACE]},
    "runtime-proofs": {"proves": True},
    "library-proofs": {"proves": True},
    "models": {"builds": ["crates/ritsu/loom", "crates/verus-memory/loom"], "proves": True},
    "liveness": {"proves": True},
    "runtime-controls": {"proves": True},
    "io-controls": {"proves": True},
    "storage-controls": {"proves": True},
    "comparison": {"builds": ["perf"]},
    "features": {"builds": [WORKSPACE, "perf"]},
    "uring": {"builds": ["crates/ritsu"]},
    "miri-memory": {"builds": ["crates/verus-memory"]},
    "miri-tasks": {"builds": ["crates/ritsu"]},
    "miri-sync": {"builds": ["crates/ritsu"]},
    "miri-io": {"builds": ["crates/ritsu"]},
}
# Workflows that this one calls, with the matrix legs that pass on their own.
CALLS = {
    "macos": {"builds": [WORKSPACE, "perf"]},
    "windows": {"builds": ["crates/ritsu", "crates/verus-async", "crates/verus-memory"]},
    "stress": {"builds": ["crates/ritsu-stress"], "legs": ["thread", "worker"]},
    "worker-stress": {"builds": ["crates/ritsu-stress", "crates/ritsu"]},
    "demo": {"builds": ["crates/ritsu-demo"], "legs": ["reactor", "worker"]},
    "weak-memory": {"proves": True, "legs": ["even", "odd"]},
    # A job of this workflow
    "counts": {"builds": ["perf/baseline"], "scripts": ["perf/baseline.py"]},
}
# Directories of a crate that only the verifier or a separate Loom crate reads.
PROOFS = ("proofs", "temporal", "irc11")
SEPARATE = (*PROOFS, "loom")
# Read by tests at run time, so no include names them.
DATA = {f"crates/ritsu-{name}": ["fuzz/corpus/"] for name in ("http", "http-proto", "ws")}
# Prose and recorded measurements. They matter only where a source includes or a script names them.
RECORDS = (".md", ".csv", ".png", ".svg")
# Its table names pages and files only as examples.
EXAMPLES = "scripts/test-ci-select.py"
COMMENT = re.compile(r"^\s*(?://|#(?![!\[])).*$", re.M)
# Kinds of files that a crate may hold. Another kind counts as unknown.
KNOWN = (".rs", ".go", ".txt", ".jsonl", ".stderr", ".proptest-regressions", *RECORDS)
RUNNER = "scripts/run-proofs.py"
WORKFLOW = ".github/workflows/ci.yml"
ALWAYS = {f"scripts/{name}" for name in ("check.sh", "bootstrap.sh", "ci-select.py", "test-ci-select.py", "cached-verus.py", "proof_inputs.py")}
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
    names = [p for p in files if p.endswith((".py", ".sh", ".yml", ".toml"))]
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
    def __init__(self, files, read, words=None, root=ROOT, scanned=None):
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
            stems = [a or b for a, b in stems] + re.findall(r"[\w-]+", " ".join(re.findall(r"\{([\w,-]+)\}", text)))
            self.words[entry] = found | {f"{stem}{end}" for stem in stems for end in (".py", ".sh")} | {
                f"check-{stem}.py" for stem in stems}
        return self.words[entry]

    def under(self, *folders):
        prefixes = tuple(f.rstrip("/") + "/" for f in folders)
        return {p for p in self.files if p.startswith(prefixes)}

    def reach(self, paths):
        """Files that these sources include, from anywhere."""
        prefix = f"{self.root}/"
        found = map(str, reached([self.root / path for path in paths if path.endswith(".rs")], self.scanned))
        return {p[len(prefix):] for p in found if p.startswith(prefix)} & self.files.keys()

    def package(self, folder):
        """Sources of one package and the folders of the packages that it names by path."""
        if folder not in self.packages:
            below = self.under(folder)
            # A workspace inside the folder is a package of its own.
            nested = [p.rsplit("/", 1)[0] for p in below if p.endswith("/Cargo.lock") and p != f"{folder}/Cargo.lock"]
            # Cargo reads no script, although a crate may keep its proof checks next to the sources.
            own = {p for p in below if not is_record(p) and not p.endswith((".py", ".sh"))} - self.under(*nested, *(f"{folder}/{part}" for part in SEPARATE))
            manifest, near = tomllib.loads(self.read(f"{folder}/Cargo.toml")), []
            for table in (manifest, *manifest.get("target", {}).values()):
                for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
                    near += [os.path.normpath(f"{folder}/{entry['path']}") for entry in table.get(kind, {}).values()
                             if isinstance(entry, dict) and "path" in entry]
            data = self.under(*DATA[folder]) if folder in DATA else set()
            self.packages[folder] = own | self.reach(own) | data, near
        return self.packages[folder]

    def built(self, folders):
        """Sources of these packages and of everything that they depend on."""
        found, seen, queue = set(), set(), list(folders)
        while queue:
            folder = queue.pop()
            if folder not in seen:
                seen.add(folder)
                own, near = self.package(folder)
                found |= own
                queue += near
        return found

    def scripts(self, words):
        """Scripts with these names, and the scripts that those name."""
        found, queue = set(), [words]
        while queue:
            words = queue.pop()
            for path in {p for p in self.files if p.endswith((".py", ".sh"))} - found - ALWAYS:
                if path.split("/")[-1] in words:
                    found.add(path)
                    names = self.named(path)
                    # The proof runner starts Python checks. It only prints the names of control scripts.
                    if path == RUNNER:
                        names = {n for n in names if n.endswith(".py")}
                    # A test loads the script under test and names others as examples.
                    if path.startswith("scripts/test-"):
                        near = {p for p in self.files if p.endswith((".py", ".sh")) and p.split("/")[-1] in names} - ALWAYS
                        found |= near
                        names = set().union(*(self.named(p) for p in near - {RUNNER}))
                    queue.append(names)
        return found

    def commands(self, suite):
        """The part of check.sh that runs a suite."""
        return re.search(rf"(?ms)^  (?:[\w-]+\|)*{suite}(?:\|[\w-]+)*\)$(.*?)^    ;;$", self.read("scripts/check.sh"))[1]

    def called(self, suite):
        if suite in CALLS:
            own = f".github/workflows/{suite}.yml"
            return self.scripts(self.named(own) if own in self.files else set()) | set(CALLS[suite].get("scripts", []))
        text = COMMENT.sub("", self.commands(suite))
        stems = re.findall(r"[\w-]+", " ".join(re.findall(r"\{([\w,-]+)\}", text)))
        return self.scripts(set(re.findall(r"[\w.-]+", text)) | {f"{stem}.py" for stem in stems})

    def known(self):
        """Files that some rule assigns to suites or to another workflow. The rest belongs to every suite."""
        folders = {p.rsplit("/", 1)[0] for p in self.files if re.fullmatch(r"(crates/[^/]+|perf|fuzz)/Cargo\.toml", p)}
        found = {p for p in self.under(*folders, "docs") if p.endswith(KNOWN)} | self.under("fuzz/corpus")
        found |= {p for p in self.under("perf") if p.endswith((".py", ".sh"))}
        found |= {p for p in self.files if is_record(p)}
        # A workflow cannot change another one. Its scripts belong to it.
        workflows = {p for p in self.files if re.fullmatch(r"\.github/workflows/[\w-]+\.yml", p)}
        used = [self.called(suite) for suite in (*SUITES, *CALLS)] + [self.scripts(self.named(p)) for p in workflows]
        return (found | (workflows - {WORKFLOW})).union(*used) - ALWAYS

    def inputs(self, suite):
        """The files that can change the result of a suite."""
        if suite not in self.chosen:
            rule = SUITES.get(suite) or CALLS[suite]
            scripts = self.called(suite)
            found = (self.files.keys() - self.assigned) | scripts | ({f".github/workflows/{suite}.yml"} & self.files.keys())
            members = [p[:-len("/Cargo.toml")] for p in self.files if re.fullmatch(r"crates/[^/]+/Cargo\.toml", p)]
            for folder in rule.get("builds", []):
                found |= self.built(members if folder == WORKSPACE else [folder])
            if rule.get("proves"):
                found |= self.under(*(f"crates/{crate}/{part}" for crate in CORE for part in ("src", *PROOFS)))
                roots = {p for p in self.files if re.match(r"crates/[^/]+/(?:proofs|temporal|irc11)/", p)}
                found |= roots | self.reach(roots)
            words = set().union(*(self.named(p) for p in scripts))
            # Scripts open production files and recorded measurements by name. They mention pages only in messages.
            found |= {p for p in self.files if ("/src/" in p and rule.get("proves") or p.startswith(("perf/", "docs/")) and not p.endswith(".md"))
                      and p.split("/")[-1] in words}
            self.chosen[suite] = found
        return self.chosen[suite]


def key(suite, source, tools):
    lines = [FORMAT, suite, *tools] + [f"{source.files[path]} {path}" for path in sorted(source.inputs(suite))]
    return hashlib.sha256("\n".join(lines).encode()).hexdigest()


def toolchains():
    """The floating compilers. CI installs whatever these channels name today."""
    dates = [urllib.request.urlopen(CHANNELS.format(c), timeout=30).read().decode().strip() for c in ("stable", "nightly")]
    return {"stable": dates[0], "nightly": dates[1]}


def ask(path, **query):
    """One answer of the GitHub API."""
    request = urllib.request.Request(
        f"{os.environ.get('GITHUB_API_URL', 'https://api.github.com')}/repos/{os.environ['GITHUB_REPOSITORY']}/{path}?"
        + urllib.parse.urlencode(query),
        headers={"Authorization": f"Bearer {os.environ['GITHUB_TOKEN']}", "Accept": "application/vnd.github+json"},
    )
    with urllib.request.urlopen(request, timeout=30) as answer:
        return json.load(answer)


def passed(name):
    """Whether GitHub stores this pass for main or for the ref under test."""
    ref, caches = os.environ.get("GITHUB_REF"), ask("actions/caches", key=name)["actions_caches"]
    # A pull request can store passes too, but only for itself.
    return any(c["key"] == name and c["ref"] in ("refs/heads/main", ref) for c in caches)


def decide(keys, known, full):
    """Suites to run and suites that already passed with the same inputs."""
    same = [suite for suite in keys if known(keys[suite])]
    return [s for s in keys if full or s not in same], same


def legs(suite):
    return [(f"{suite}-{leg}", leg) for leg in CALLS[suite].get("legs", [])] or [(suite, "")]


def calls(keys, chosen):
    """For each called workflow with work left, the legs to run and the hash for their passes."""
    found = {}
    for suite in CALLS:
        if left := [(name, leg) for name, leg in legs(suite) if name in chosen]:
            found[suite] = {"legs": json.dumps([leg for _, leg in left]), "hash": keys[left[0][0]].rsplit("-", 1)[1]}
    return found


def known_or_run(name):
    try:
        return passed(name)
    except (OSError, KeyError, ValueError) as error:
        # Without an answer the suite runs.
        print(f"No answer for {name}: {error}", file=sys.stderr)
        return False


def audit(source, suite, log):
    """Tracked files that a suite opened although they are not among its inputs."""
    opened = {os.path.normpath(p) for p in re.findall(r"= \d+<([^>]+)>", log)}
    tracked = {os.path.relpath(p, source.root) for p in opened if p.startswith(f"{source.root}/")} & source.files.keys()
    return sorted(tracked - source.inputs(suite) - ALWAYS), len(tracked)


def older(runs, current):
    """Runs before this one. A newer push may already have repaired the suite."""
    return sorted((r for r in runs if not current or r["id"] < int(current)), key=lambda r: -r["id"])


def history(runs, jobs, suites):
    """For each suite the last commit that passed and the first that failed since. Newest run first."""
    good, bad = {}, {}
    for run in runs:
        if len(good) == len(suites):
            break
        results = jobs(run["id"])
        for suite in suites - good.keys():
            if results.get(suite) == "success":
                good[suite] = run["head_sha"]
            elif results.get(suite) in ("failure", "timed_out"):
                bad[suite] = run["head_sha"]
    return good, bad


# From best to worst. A job that still runs has no result.
RESULTS = ["skipped", "success", None, "neutral", "cancelled", "timed_out", "failure"]


def outcomes(jobs):
    """The result of each suite. A called workflow passes only if none of its jobs failed."""
    found = {}
    for job in jobs:
        if match := re.fullmatch(r"check \(([\w-]+)\)|([\w-]+) / .*|(counts)", job["name"]):
            suite, result = match[1] or match[2] or match[3], job["conclusion"]
            if suite not in found or RESULTS.index(result) > RESULTS.index(found[suite]):
                found[suite] = result
    return found


def red(source, suites):
    """Say since when suites fail and which commits changed their inputs then."""
    def jobs(run):
        found = ask(f"actions/runs/{run}/jobs", per_page=100)["jobs"]
        return outcomes(found)

    runs = older(ask("actions/workflows/ci.yml/runs", branch="main", per_page=60)["workflow_runs"], os.environ.get("GITHUB_RUN_ID"))
    good, bad = history(runs, jobs, set(suites))
    lines = []
    for suite in suites:
        first = bad.get(suite, os.environ["GITHUB_SHA"])
        lines.append(f"### {suite} fails since {first[:8]}\n")
        if suite not in good:
            lines.append("No pass in the last 60 runs.\n")
            continue
        lines.append(f"It last passed at {good[suite][:8]}. These commits changed its inputs in between:\n")
        for commit in git("log", "--format=%h\t%an: %s", f"{good[suite]}..{first}").splitlines():
            number, text = commit.split("\t", 1)
            changed = git("diff-tree", "--root", "--no-commit-id", "--name-only", "-r", "-m", number).splitlines()
            if hits := sorted(set(changed) & source.inputs(suite)):
                more = f" and {len(hits) - 1} more" if len(hits) > 1 else ""
                lines.append(f"- {number} {text} ({hits[0]}{more})")
        lines.append("")
    return "\n".join(lines)


def main(arguments):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--explain", metavar="REV")
    parser.add_argument("--audit", nargs=2, metavar=("SUITE", "LOG"))
    parser.add_argument("--red", nargs="+", metavar="SUITE")
    parser.add_argument("--failed", action="store_true", help="print the suites that failed in this run")
    options = parser.parse_args(arguments)
    if options.failed:
        jobs = ask(f"actions/runs/{os.environ['GITHUB_RUN_ID']}/jobs", per_page=100)["jobs"]
        print(*(suite for suite, result in outcomes(jobs).items() if result in ("failure", "timed_out")), sep="\n")
        return 0
    read = lambda path: (ROOT / path).read_text(errors="replace")
    source = Tree(tree(), read)
    if options.audit:
        missing, count = audit(source, options.audit[0], Path(options.audit[1]).read_text(errors="replace"))
        print(f"{options.audit[0]} opened {count} tracked files. Missing in its inputs: {len(missing)}", *missing, sep="\n  ")
        return int(bool(missing) or not count)
    if options.red:
        print(red(source, options.red))
        return 0
    if options.explain:
        files, old = source.files, tree(options.explain)
        gone = Tree(old, contents(old).get)
        moved = {p for p in files.keys() | old.keys() if files.get(p) != old.get(p)}
        for suite in (*SUITES, *CALLS):
            reads = source.inputs(suite)
            hits = sorted(p for p in moved if p in reads or p in gone.inputs(suite))
            print(f"{suite}: {len(hits)} changed inputs" + "".join(f"\n  {p}" for p in hits[:5]))
        return 0
    dates, keys = toolchains(), {}
    for suite in (*SUITES, *CALLS):
        tools = [dates["stable"], os.environ.get("ImageOS", ""), *([dates["nightly"]] if suite.startswith("miri-") else [])]
        digest = key(suite, source, tools)
        for name in [suite] if suite in SUITES else [name for name, _ in legs(suite)]:
            keys[name] = f"passed-{name}-{digest}"
    known = known_or_run if "GITHUB_TOKEN" in os.environ else lambda name: False
    chosen, same = decide(keys, known, options.full)
    rows = [f"| {s} | {'run' if s in chosen else 'skip'} | {'same inputs passed' if s in same else 'no pass with these inputs'} |"
            for s in keys]
    summary = "\n".join(["| Suite | Decision | Reason |", "| --- | --- | --- |", *rows]) + "\n"
    print(summary)
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a") as file:
            print("matrix=" + json.dumps([{"suite": s, "key": keys[s]} for s in chosen if s in SUITES]), file=file)
            print("calls=" + json.dumps(calls(keys, chosen)), file=file)
            print("same=" + json.dumps(same), file=file)
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as file:
            file.write(summary)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
