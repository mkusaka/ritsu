"""Fresh H1 lifecycle controls. Only the generated archive contains the moving serve binding."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

import baseline as b
import protocells as p
from fresh_spawn_trial import settings
from help_cost import cut
from stage2_attribution import FRESH, order
from swap_checks import help_sample

CARGO = ['cargo', '+' + b.RUST]
ARMS = ('present', 'candidate', 'tokio', 'eager')


def prepare(tree):
    http = tree / 'crates/ritsu-http/src'
    moving = http / 'moving_serve.rs'
    shutil.copyfile(http / 'serve.rs', moving)
    cut(http / 'lib.rs', 'mod serve;', 'mod serve;\npub mod moving_serve;')
    cut(moving, 'io::{AsyncRead, AsyncWrite, TcpListener, TcpStream},\n    runtime::Spawner,',
        'io::{AsyncRead, AsyncWrite},')
    cut(moving, 'use crate::{\n    handlers::', 'use ritsu_core_proto::{net::{TcpListener, TcpStream}, runtime::Spawner};\nuse crate::{\n    handlers::')
    cut(moving, 'TcpListener::accept(self).await', '''let stream = TcpListener::accept(self).await?;
        let peer = stream.peer_addr()?;
        Ok((stream, peer))''')
    cut(moving, 'tasks.spawn_wait(connection)', 'async { Ok::<_, ()>(tasks.spawn_wait(connection).await) }')
    home = tree / 'perf/receive'
    with (tree / 'perf/h2-server/Cargo.toml').open('a') as manifest:
        print('ritsu-core-proto = { path = "../../crates/ritsu-core-proto" }', file=manifest)
    cut(home / 'Cargo.lock', 'name = "ritsu-http-replay"\nversion = "0.1.0"\ndependencies = [\n "ritsu",',
        'name = "ritsu-http-replay"\nversion = "0.1.0"\ndependencies = [\n "ritsu",\n "ritsu-core-proto",')
    fixture = home / 'src/bin/protocells.rs'
    shutil.copyfile(tree / 'perf/fresh_serve.rs', fixture.with_suffix('') / 'lifecycle.rs')
    cut(fixture, 'mod census;', 'mod census;\n#[path = "protocells/lifecycle.rs"]\nmod lifecycle;')
    cut(fixture, '    let port = listener.local_addr()?.port();', '''    if let Ok(case) = std::env::var("FRESH_LISTENER") {
        assert!(matches!(case.as_str(), "serve" | "spawned"));
        return lifecycle::listen(cell, listener, workers, case == "spawned");
    }
    let port = listener.local_addr()?.port();''')
    return home


def build(tree, home, out, extra=(), env=None):
    binaries = {}
    for arm in ARMS:
        if arm == 'eager':
            cut(tree / 'crates/ritsu-core-proto/src/net.rs', '''        socket.set_nonblocking(true)?;
        // Unlike an accepted socket this one may already have duplicates.
        Ok(Self(Async(crate::source::Io::new(socket))))''', '        Async::new(socket).map(Self)')
        name = 'candidate' if arm == 'eager' else arm
        subprocess.run([*CARGO, 'build', '--release', '--locked', '--bin', 'protocells',
                        '--features', 'replacement-candidate', *extra], cwd=home, check=True,
                       env=os.environ | (env or {}) | {'PROTOCELLS_ARM': name})
        path = home / 'target'
        if '--target' in extra:
            path /= extra[extra.index('--target') + 1]
        binary = binaries[arm] = tree / arm
        shutil.copy2(path / 'release/protocells', binary)
        assert subprocess.check_output([binary, 'arm'], text=True).strip() == name
        with binary.open('rb') as f, (out / 'binaries.txt').open('a') as receipt:
            print(arm, hashlib.file_digest(f, 'sha256').hexdigest(), file=receipt)
    return binaries


def screen(tree, home, out, cpus, host):
    b.build_prototypes((b.CANDIDATE,))
    held = help_sample(b.program('probe', b.CANDIDATE), b.program('probe', b.CANDIDATE + '@0'),
                       tuple(map(int, cpus[0].split(','))), 2, 200, out / 'held.log')
    (out / 'held.json').write_text(json.dumps(held) + '\n')
    if held['lost'] or held['held_p99_us'] > 3000 or held['plant_held_us'] < 25000:
        raise RuntimeError(f'held probe or no-help control failed: {held}')
    binaries = build(tree, home, out)
    with (out / 'native.jsonl').open('w', buffering=1) as log:
        for case in ('external', 'serve', 'spawned'):
            arms = ARMS if case == 'external' else ARMS[:-1]
            with settings(**({} if case == 'external' else {'FRESH_LISTENER': case})):
                for protocol in FRESH if case == 'external' else ('h1',):
                    for n in range(5):
                        starts = order(arms, host + n)
                        if (host + n) % 2:
                            starts.reverse()
                        for arm, label in starts:
                            row = p.sample(binaries, arm, protocol, 'fresh', 'paced', cpus, False, 2)
                            print(json.dumps(dict(case=case, protocol=protocol, arm=arm, label=label,
                                                  round=n, **row)), file=log)
                    print(case, protocol, flush=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--out', type=Path, required=True)
    cli.add_argument('--host', type=int, required=True)
    args = cli.parse_args()
    out = args.out.resolve()
    out.mkdir(exist_ok=True)
    cpus = p.placement(False)
    if not b.ARM or not b.LINUX or cpus[2] != 2 or not cpus[3] or os.getenv('GITHUB_ACTIONS') != 'true':
        cli.error('requires a hosted ARM64 job with separate client, two server cores and observer')
    (out / 'placement.json').write_text(json.dumps(cpus) + '\n')
    with tempfile.TemporaryDirectory() as tmp:
        tree = Path(tmp)
        p.archive(p.ROOT, 'HEAD', tree)
        home = prepare(tree)
        screen(tree, home, out, cpus, args.host)


if __name__ == '__main__':
    main()
