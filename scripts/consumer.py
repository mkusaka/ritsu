"""Run packaged examples and a reader's doctests. Called by packages.sh."""
import http.client
import os
import re
import select
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from contextlib import contextmanager
from pathlib import Path

USERS = sys.argv[1:]
# The reader workspace resolves optional dependencies of its members, even when off.
PRIVATE = {'ritsu-core-proto', 'ritsu-debug'}
PACKAGES = USERS + ['ritsu-macros', 'verus-memory', 'verus-async'] + sorted(PRIVATE)
CARGO = ['cargo', '+stable', '--offline', '--quiet']
RAN = set()


def unpack(root):
    # Lock generation would resolve unpublished dependencies against the index.
    args = [arg for name in PACKAGES for arg in ('-p', name)]
    subprocess.run(CARGO + ['package', '--locked', '--no-verify', '--allow-dirty',
                   '--exclude-lockfile', '--target-dir', root, *args], check=True)
    crates = root / 'crates'
    crates.mkdir()
    patches = []
    for name in PACKAGES:
        archive, = (root / 'package').glob(f'{name}-[0-9]*.crate')
        with tarfile.open(archive) as package:
            package.extractall(crates, filter='data')
        (crates / archive.stem).rename(crates / name)
        patches.append(f'{name} = {{ path = "crates/{name}" }}')
    # Private replay builds the extracted HTTP sources under a second name.
    (root / 'perf/h2-server').mkdir(parents=True)
    shutil.copy('perf/h2-server/Cargo.toml', root / 'perf/h2-server')
    shutil.copy('Cargo.lock', root)
    (root / 'Cargo.toml').write_text('''[workspace]
members = ["crates/*"]
resolver = "2"
[package]
name = "reader"
version = "0.0.0"
edition = "2021"
publish = false
[features]
default = ["test-clock"]
test-clock = ["ritsu/test-clock"]
[dependencies]
ritsu = "0.1"
ritsu-http-proto = "0.1"
ritsu-http = { version = "0.1", features = ["unstable-h2"] }
ritsu-tls = "0.1"
ritsu-ws = { version = "0.1", features = ["http"] }
rcgen = { version = "0.14", default-features = false, features = ["aws_lc_rs", "pem"] }
[dev-dependencies]
ritsu-compat = { version = "0.1", features = ["hyper"] }
hyper = { version = "1", features = ["server", "http1"] }
http-body-util = "0.1"
[patch.crates-io]
ritsu-http-replay = { path = "perf/h2-server" }
''' + '\n'.join(patches) + '\n')


def dry_run(root):
    # An ordinary consumer, with no workspace members or private dev packages.
    # The only stand-in for publication is the registry patch to each archive.
    project = root / 'publish-dry-run'
    project.mkdir()
    dependencies = []
    patches = []
    options = {'ritsu': '"macros"', 'ritsu-ws': '"http"', 'ritsu-tls': '"http", "webpki-roots"',
               'ritsu-compat': '"hyper", "tokio-io", "futures-io"'}
    published = set(PACKAGES) - PRIVATE
    for name in sorted(published):
        patches.append(f'{name} = {{ path = "../crates/{name}" }}')
        if name in USERS:
            manifest = root / 'crates' / name / 'Cargo.toml'
            version = tomllib.loads(manifest.read_text())['package']['version']
            dependencies.append(f'{name} = {{ version = "={version}", features = [{options.get(name, "")}] }}')
    (project / 'Cargo.toml').write_text('''[workspace]
[package]
name = "publish-dry-run"
version = "0.0.0"
edition = "2021"
[dependencies]
''' + '\n'.join(dependencies) + '\n[patch.crates-io]\n' + '\n'.join(patches) + '\n')
    (project / 'src').mkdir()
    (project / 'src/lib.rs').touch()
    shutil.copy(root / 'Cargo.lock', project)
    subprocess.run(CARGO + ['check', '--manifest-path', project / 'Cargo.toml'], check=True, timeout=300)
    locked = tomllib.loads((project / 'Cargo.lock').read_text())['package']
    assert {p['name'] for p in locked if 'source' not in p} == published | {'publish-dry-run'}
    assert not any(p['name'] in published and 'source' in p for p in locked)
    assert not (PRIVATE | {'ritsu-check', 'ritsu-http-replay'}) & {p['name'] for p in locked}
    print(f'{len(USERS)} extracted user crates passed the publish dry run', flush=True)


def reader(root):
    src = root / 'src'
    src.mkdir()
    shutil.copy('scripts/consumer.rs', src / 'main.rs')
    pages = [Path(shutil.copy(f'docs/{name}', root))
             for name in ('guide.md', 'coming-from-tokio.md', 'serve-both.md')]
    docs = [*pages, *(root / 'crates' / n / 'README.md' for n in USERS)]
    with (src / 'lib.rs').open('w') as lib, (src / 'snippets.rs').open('w') as snippets:
        for index, doc in enumerate(docs):
            text = doc.read_text()
            if re.search(r'^```rust.*(ignore|no_run)', text, re.M):
                raise ValueError(f'{doc}: untested snippet')
            print(doc.relative_to(root), text.count('```rust'), 'snippets', flush=True)
            print(f'#[doc = include_str!("../{doc.relative_to(root)}")] pub struct Page{index};', file=lib)
            if doc in pages:
                continue  # Repository pages are not archive members.
            for link in re.findall(r'\]\(([^)#]+)', text):
                if '://' not in link:
                    target = (doc.parent / link).resolve()
                    if not target.is_relative_to(doc.parent) or not target.exists():
                        raise ValueError(f'{doc}: broken package link {link}')
            # In addition to verbatim doctests, expose function-only blocks to loopback callers.
            for block in re.findall(r'^```rust\n(.*?)^```', text, re.M | re.S):
                function = re.search(r'^async fn (\w+)', block, re.M)
                if function and '\n# ' not in block:
                    body = re.sub('^async fn ', 'pub async fn ', block, flags=re.M)
                    print(f'pub mod {function[1]} {{\n{body}}}', file=snippets)


def check(root):
    os.chdir(root)
    os.environ.update(CARGO_TARGET_DIR=str(root / 'target'), TMPDIR=str(root), QUOTA='42',
                      CARGO_PROFILE_DEV_DEBUG='0', CARGO_INCREMENTAL='0')
    subprocess.run(CARGO + ['test', '-p', 'reader', '--doc'], check=True, timeout=300)
    # A cached registry release must never silently replace a local patch.
    locked = tomllib.loads(Path('Cargo.lock').read_text())['package']
    local = {p['name'] for p in locked if 'source' not in p}
    assert set(PACKAGES) <= local and 'ritsu-http-replay' in local
    assert not any(p['name'] in local and 'source' in p for p in locked)
    subprocess.run(CARGO + ['build', '-p', 'reader'], check=True, timeout=120)
    args = [arg for name in USERS for arg in ('-p', name)]
    features = 'ritsu/process,ritsu/macros,ritsu-compat/hyper,ritsu-tls/http,ritsu-tls/webpki-roots,ritsu-ws/http,ritsu-http/unstable-h2'
    subprocess.run(CARGO + ['build', '--examples', *args, '--features', features], check=True, timeout=300)


def binary(name):
    if name == 'reader':
        return Path('target/debug/reader')
    print('example:', name, flush=True)
    RAN.add(name)
    return Path('target/debug/examples') / name


def run(name, *args):
    return subprocess.check_output([binary(name), *args], timeout=45)


@contextmanager
def server(name, *args):
    with subprocess.Popen([binary(name), *args], stdout=subprocess.PIPE, text=True) as proc:
        try:
            if not select.select([proc.stdout], [], [], 15)[0]:
                raise TimeoutError(name)
            line = proc.stdout.readline()
            match = re.search(r':(\d+)', line)
            if not match:
                raise RuntimeError(f'{name} did not announce its port: {line}')
            yield int(match[1]), proc
        finally:
            if proc.poll() is None:
                proc.kill()


def request(port, path='/', data=None):
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=5)
    try:
        conn.request('POST' if data else 'GET', path, data)
        response = conn.getresponse()
        assert response.status == 200, response.status
        return response.read()
    finally:
        conn.close()


def examples():
    with server('reader') as (port, proc):
        print('README function calls passed', flush=True)
        assert run('autobahn_client', f'127.0.0.1:{port}') == b'Ran 1 cases\n'
        assert proc.wait(timeout=10) == 0
    os.environ.update(RITSU_FILE_ROUNDS='1', RITSU_SOAK_SECONDS='1')
    for name in ['hello', 'roundtrip', 'counter', 'supervise', 'supervised', 'file_pipeline',
                 'inbox', 'fanout', 'steal', 'stress', 'soak']:
        run(name)
    run('core_soak', 'clients=2', 'seconds=1', 'seed=42')
    local = '127.0.0.1:0'
    with server('hello_server', local, '2') as (port, proc):
        run('http_load', '4', '2', f'127.0.0.1:{port}')
        assert proc.wait(timeout=10) == 0, 'graceful shutdown failed'
    with server('kv_server', local) as (port, _):
        request(port, '/health')
    with server('requests', 'http1', '0') as (port, _):
        assert request(port, '/echo', b'echo') == b'echo'
    with server('https_server', local) as (port, proc):
        ca = f'ritsu-ca-{proc.pid}.pem'
        host = f'localhost:{port}'
        assert run('https_get', host, ca) == b'Hello over TLS\n'
        assert run('https_client', f'https://{host}/', ca) == b'Hello over TLS\n'
    with server('http_server', '0') as (port, _):
        assert b'WebSocket' in request(port)
    with server('echo_server', local) as (port, _):
        assert run('client', f'127.0.0.1:{port}', 'hello') == b'hello\n'
    targets = {example['name'] for name in USERS
               for example in tomllib.loads(Path(f'crates/{name}/Cargo.toml').read_text()).get('example', [])}
    assert RAN == targets, f'example coverage mismatch: {RAN ^ targets}'
    print(f'{len(targets)} packaged examples passed')


if not __debug__:
    sys.exit('Package checks require Python assertions')
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory).resolve()
    if root.is_relative_to(Path.cwd()):
        sys.exit('Set TMPDIR outside the checkout')
    unpack(root)
    reader(root)
    check(root)
    examples()
    dry_run(root)
