"""Compare the working tree with a Git revision. Run from the workspace root."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


# Defaults first, then supported opt-ins. Keep TLS providers separate.
FEATURES = {
    "ritsu": ["macros,diagnostics,inline-readiness,signal,process,uring"],
    "ritsu-http-proto": [],
    "ritsu-http": [],
    "ritsu-tls": [f"http,tls12,webpki-roots,platform-verifier,{provider}" for provider in ("aws-lc-rs", "ring")],
    "ritsu-ws": ["http"],
    "ritsu-compat": ["futures-io,tokio-io,hyper"],
}


def rustls(root):
    graph = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version=1"], cwd=root))
    tls = next(p["id"] for p in graph["packages"] if p["name"] == "ritsu-tls" and p["id"] in graph["workspace_members"])
    node = next(n for n in graph["resolve"]["nodes"] if n["id"] == tls)
    return next(d["pkg"] for d in node["deps"] if d["name"] == "rustls")


def compare(base):
    old, new = rustls(base), rustls(".")
    failed = old != new
    if failed:
        print(f"Review ritsu-tls public rustls dependency: {old} -> {new}", flush=True)
    for crate, variants in FEATURES.items():
        for features in [None, *variants]:
            flags = ["--only-explicit-features", "--features", features] if features else ["--default-features"]
            print(f"\n{crate} {features or 'defaults'}", flush=True)
            result = subprocess.run(["cargo", "semver-checks", "check-release", "-p", crate,
                                     "--baseline-root", base, "--release-type", "patch", "--color", "never", *flags])
            if result.returncode:
                failed = True
    return failed


if __name__ == "__main__":
    revision, = sys.argv[1:]
    with tempfile.TemporaryDirectory() as base:
        archive = Path(base) / "base.tar"
        subprocess.run(["git", "archive", "-o", archive, revision], check=True)
        subprocess.run(["tar", "-xf", archive, "-C", base], check=True)
        sys.exit(compare(base))
