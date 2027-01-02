"""Apply a single listener trial only in a disposable archive, never in the source checkout."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess

import baseline as b
from fresh_lifecycle import ARMS, build
from help_cost import cut
import protocells as p
from stage2_attribution import order
from swap_checks import help_sample

ISOLATION = 'd6501f71a801e7e343b358a9c60bff05851140915922027683eba005ab7281e1'
REAP = '''        while let Some(Some((key, _))) = now(|| tasks.join_next()).await {
            peers.remove(&key);
        }'''


def batch(path):
    cut(path, REAP, '''        if tasks.len() >= config.max_connections.min(32) {
''' + REAP + '''
        }''')
    # Even a zero grace period must not count an already completed partial batch as aborted.
    cut(path, '        report.aborted = tasks.len();', REAP + '\n        report.aborted = tasks.len();')


def pump(path):
    moving = path.name == 'moving_serve.rs'
    helper = (p.ROOT / 'perf/supervisor_pump.rs').read_text()
    if moving:
        # A normal roll entry, not a Sweep that can enter during shutdown. Do not escape a scope.
        rt = path.parents[2] / 'ritsu-core-proto/src/runtime.rs'
        anchor = '    /// Start a task that belongs to no scope'
        cut(rt, anchor, '''    pub fn trial_pump<F>(&self, future: F) -> Option<Handle<F::Output>>
    where F: Future + Send + 'static, F::Output: Send + 'static {
        let current = current();
        if limit_of(current.as_deref()).is_some() { return None; }
        let (home, here) = self.home_near(current.as_deref());
        Some(self.start(future, home, here, None, false, Kind::Task))
    }

''' + anchor)
        spawn = 'spawner.trial_pump(work)'
        fixture = path.parents[3] / 'perf/receive/src/bin/protocells.rs'
        anchor = '        [mode] if mode == "arm" => {'
        cut(fixture, anchor, '''        [mode, count] if mode == "pump" => {
            ritsu_http::moving_serve::rescue(count.parse()?);
            Ok(())
        }
''' + anchor)
        helper += (p.ROOT / 'perf/supervisor_rescue.rs').read_text()
    else:
        # This compatibility binding only has charged public tasks. Yield the slot on pressure.
        spawn = 'spawner.spawn(work).ok()'
        anchor = '        let connection = Box::pin(connection);'
        cut(path, anchor, '        pressure.store(true, std::sync::atomic::Ordering::Relaxed);\n' + anchor)
        anchor = '                peers.insert(key, peer);'
        cut(path, anchor, anchor + '\n                pressure.store(false, std::sync::atomic::Ordering::Relaxed);')
    cut(path, 'trait Accept {', "trait Accept: Send + 'static {")
    cut(path, 'struct Stop {', helper.replace('spawn_pump(spawner, work)', spawn) + '\n#[derive(Clone)]\nstruct Stop {')
    cut(path, '    let result = loop {', '''    let pressure = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut stopped = None;
    let observer = stop.clone();
    let (result, mut tasks, mut peers, mut report, handlers, closing, config) =
        drive_pump(&spawner, &observer, &mut stopped, pressure.clone(), async move {
    let result = loop {''')
    cut(path, '    let grace_end = ritsu::time::now().checked_add(config.grace);', '''    (result, tasks, peers, report, handlers, closing, config)
    }).await?;
    let start = stopped.unwrap_or_else(ritsu::time::now);
    let grace_end = if config.abort.is_cancelled() { Some(start) } else { start.checked_add(config.grace) };''')


def screen(tree, home, out, cpus, host, trial):
    b.build_prototypes((b.CANDIDATE,))
    held = help_sample(b.program('probe', b.CANDIDATE), b.program('probe', b.CANDIDATE + '@0'),
                       tuple(map(int, cpus[0].split(','))), 2, 200, out / 'held.log')
    (out / 'held.json').write_text(json.dumps(held) + '\n')
    binaries = build(tree, home, out)
    ordinary = tree / 'ordinary'
    shutil.copy2(binaries['candidate'], ordinary)
    {'batch': batch, 'pump': pump}[trial](tree / 'crates/ritsu-http/src/moving_serve.rs')
    binaries[trial] = build(tree, home, out, arms=('candidate',))['candidate']
    binaries['candidate'] = ordinary
    if trial == 'pump':
        for count in (200, 40):
            with (out / f'pump-{count}.txt').open('w') as log:
                subprocess.run(['taskset', '-c', cpus[0], binaries[trial], 'pump', str(count)],
                               check=True, stdout=log, timeout=90)
    with (out / 'native.jsonl').open('w', buffering=1) as log:
        for reuse in (False, True):
            for n in range(5):
                starts = order((*ARMS, trial), host + n)
                if (host + n) % 2:
                    starts.reverse()
                for arm, label in starts:
                    row = p.sample(binaries, arm, 'h1', 'fresh', 'paced', cpus, False, 2, reuse=reuse)
                    print(json.dumps(dict(reuse=reuse, arm=arm, label=label, round=n, **row)), file=log)
    if held['lost'] or held['held_p99_us'] > 3000 or held['plant_held_us'] < 25000:
        raise RuntimeError(f'held probe or no-help control failed: {held}')


def controls(tree):
    tree.mkdir()
    p.archive(p.ROOT, ISOLATION, tree)
    {'batch': batch, 'pump': pump}[os.environ['TRIAL']](tree / 'crates/ritsu-http/src/serve.rs')
    # Keep the real socket registration, address table and production proof cuts.
    subprocess.run(['cargo', '+' + b.RUST, 'test', '--locked', '-p', 'ritsu-http', '--lib',
                    '--test', 'serve', '--test', 'server', '--test', 'close', '--test', 'upgrade',
                    '--test', 'duplex', '--test', 'monitor'], cwd=tree, check=True)
    subprocess.run(['bash', 'scripts/bootstrap.sh'], cwd=tree, check=True)
    for script in ('http-server-proof', 'http-links'):
        subprocess.run(['python3', f'scripts/{script}.py'], cwd=tree, check=True)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('tree', type=Path)
    controls(cli.parse_args().tree.resolve())
