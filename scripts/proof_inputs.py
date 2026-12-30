"""Find the files that a Rust or Verus root can read."""
import hashlib
import os
from pathlib import Path
import re

INCLUDE = re.compile(r'(?:include(?:_str|_bytes)?\s*!\s*[({\[]|\bpath\s*=)\s*(?:r#*)?"([^"]+)"')
MODULE = re.compile(r"\bmod\s+(\w+)\s*;")


def reached(starts, cache, *, include_missing=False):
    """Files that these roots can read, by a scan that may only include too many.

    It also follows include! inside macro definitions and inactive cfg, and
    keeps every location where a module could live.
    """
    seen, queue = set(), [Path(os.path.normpath(start)) for start in starts]
    while queue:
        path = queue.pop()
        if path in seen:
            continue
        if not path.is_file():
            if include_missing:
                seen.add(path)
            continue
        seen.add(path)
        if path.suffix != ".rs":
            continue
        if path not in cache:
            text = path.read_text()
            found = [path.parent / name for name in INCLUDE.findall(text)]
            for name in MODULE.findall(text):
                for base in (path.parent, path.parent / path.stem):
                    found += [base / f"{name}.rs", base / name / "mod.rs"]
            cache[path] = [Path(os.path.normpath(p)) for p in found]
        queue += cache[path]
    return seen


def verifier_identity(verifier, environment):
    """Both cache layers must see the tools behind the installed launcher."""
    binary = Path(verifier).resolve()
    if (binary.parent / 'real').is_symlink():
        binary = (binary.parent / 'real').resolve()
    folder = binary.parent
    total = hashlib.sha256(environment.get('VERUS_EXTRA_ARGS', '').encode())
    solver = Path(environment.get('VERUS_Z3_PATH') or folder / 'z3')
    for path in (binary, folder / 'rust_verify', solver, folder / 'version.json', folder / 'version.txt', folder / 'vstd.vir'):
        if path.is_file():
            with path.open('rb') as stream:
                total.update(hashlib.file_digest(stream, 'sha256').digest())
        else:
            total.update(b'missing')
    return total.hexdigest()


def shared(root):
    """The main checkout of a worktree. All worktrees keep passes and answers there."""
    link = Path(root) / ".git"
    if link.is_file():
        folder = Path(link.read_text().split("gitdir:", 1)[1].strip())
        if folder.parent.name == "worktrees" and (folder.parents[2] / ".tools").is_dir():
            return folder.parents[2]
    return Path(root)
