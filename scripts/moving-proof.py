"""Rehearsal: bind the queue, park, admission and close proofs to the public build."""
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / 'crates/ritsu/src/core'
PROTO = ROOT / 'crates/ritsu-core-proto'
helpers = runpy.run_path(str(ROOT / 'scripts/future-cuts.py'))
body, exact, compact = (helpers[name] for name in ('body', 'exact', 'compact'))


def check(runtime):
    exact(runtime, 'fn stop_polling(', 'self.phase.raise(Stage::Stopping); self.refuse();')
    exact(runtime.split('pubfnclose(&self)', 1)[0], 'fn close(&self)', '''
        self.stop_polling();
        self.phase.raise(Stage::Ending);
        self.unpark_all();
    ''')
    exact(runtime, 'fn refuse(&self)', '''
        self.phase.raise(Stage::Refusing);
        closing::refuse(self, &self.bell);
        if let Some(seats) = &self.seats { self.exits.announce(seats.close()); }
    ''')
    exact(runtime, 'fn is_open(&self)', 'self.shared().phase.now() == Stage::Open')
    submit = body(runtime, 'fn submit<F>(')
    if not submit.startswith(compact('''
        let current = current();
        let (home, here) = self.home_near(current.as_deref());
        let mut locked = self.shared().workers[home.worker].lock();
        if !self.is_open() { return Err(future); }
    ''')) or not submit.endswith(compact('''
        seat.keep();
        let (task, handle) = task::new(future, header);
        let Ok(slot) = locked.queue.roll.admit(task.reference(), Kind::Task) else {
            unreachable!("open roll")
        };
        self.publish(locked, task, slot, here);
        Ok(handle)
    ''')):
        raise ValueError('review submission under the refusal lock')


if __name__ == '__main__':
    runtime = compact((CORE / 'runtime.rs').read_text())
    check(runtime)
    for cut in ('self.stop_polling();', 'self.phase.raise(Stage::Stopping);', 'closing::refuse(self,&self.bell);',
                'returnErr(future);', 'seat.keep();', 'self.publish(locked,task,slot,here);'):
        try:
            check(runtime.replace(cut, ''))
        except ValueError:
            print('Rejected removal of', cut)
        else:
            raise SystemExit(f'unchecked cut: {cut}')

    # Track every projected input for the affected-check cache, including std_specs.
    from proof_inputs import INCLUDE
    with tempfile.TemporaryDirectory() as tmp:
        for name in ('queue', 'token', 'room', 'closing'):
            proof = (PROTO / 'proofs' / (name + '.rs')).read_text()
            for include, module in INCLUDE.findall(proof):
                path = include or module
                source = (PROTO / 'proofs' / path).resolve()
                original = source.read_bytes()
                if source.is_relative_to(PROTO / 'src'):
                    source = CORE / source.relative_to(PROTO / 'src')
                    if source.read_bytes() != original:
                        raise ValueError(f'review divergence of {source}')
                proof = proof.replace(f'"{path}"', f'"{source}"')
            target = Path(tmp) / (name + '.rs')
            target.write_text(proof)
            subprocess.run([os.environ['VERUS'], target], check=True)
