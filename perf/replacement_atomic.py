"""Executed ARM64 atomic paths in the binaries used by each replacement comparison."""
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import runpy
import subprocess

LSE = runpy.run_path(str(Path(__file__).with_name('lse-receipt.py')))
ARM_RUST = LSE['COMPARE_RUST']
X64_RUST = '1.101.0'
HOST = 'aarch64-unknown-linux-gnu'
NAME = 'replacement-atomics.json'


def record(out, toolchain, binaries):
    if platform.machine() != 'aarch64' or os.getenv('REPLACEMENT_ATOMICS') != '1':
        return
    overrides = ('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_BUILD_RUSTFLAGS', 'CARGO_BUILD_TARGET',
                 'CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS', 'CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER',
                 'RUSTC', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER')
    if any(os.getenv(key) for key in overrides):
        raise ValueError('ARM64 qualification requires the default GNU target, flags and linker')
    version = subprocess.check_output(['rustc', '+' + toolchain, '-vV'], text=True)
    images, arms = {}, {}
    for arm, binary in binaries.items():
        binary = Path(binary).resolve()
        if binary not in images:
            with binary.open('rb') as stream:
                digest = hashlib.file_digest(stream, 'sha256').hexdigest()
            images[binary] = dict(sha256=digest, mode=LSE['receipt'](binary))
        arms[arm] = images[binary]
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    data = dict(revision=revision, channel=toolchain, rustc=version, arms=arms)
    out.mkdir(parents=True, exist_ok=True)
    (out / NAME).write_text(json.dumps(data, indent=2) + '\n')
    require(data, revision, toolchain, binaries)


def require(data, revision, channel, arms):
    if (not isinstance(data, dict) or channel not in (ARM_RUST, 'stable') or not revision
            or data.get('revision') != revision or data.get('channel') != channel):
        raise ValueError('missing or mismatched ARM64 atomic receipt revision/toolchain')
    version = str(data.get('rustc', '')).splitlines()
    releases = [line.removeprefix('release: ') for line in version if line.startswith('release: ')]
    if (f'host: {HOST}' not in version or len(releases) != 1
            or (not re.fullmatch(r'\d+\.\d+\.\d+', releases[0]) if channel == 'stable' else releases[0] != ARM_RUST)):
        raise ValueError('need the official portable ARM64 compiler receipt')
    images = data.get('arms', {})
    if (not arms or not isinstance(images, dict) or set(images) != set(arms)
            or any(not isinstance(row, dict) or not re.fullmatch(r'[0-9a-f]{64}', str(row.get('sha256')))
                   or not isinstance(row.get('mode'), str) for row in images.values())):
        raise ValueError('missing ARM64 measurement binary receipt')
    modes = [image.get('mode') for image in images.values()]
    if 'inline-lse' in modes:
        raise ValueError('inline LSE requires nonportable target flags; diagnostic only')
    LSE['require_match'](modes)