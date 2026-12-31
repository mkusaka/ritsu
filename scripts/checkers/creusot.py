"""Check final HTTP/2 credit and preface scan bounds, not delivery or byte equality."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from contracts import FRAME, ROOT, RULES, item, mutate

HOME = ROOT / '.tools/deductive/creusot'
SRC = HOME / 'creusot-0.16.0'
BIN = SRC / 'target/debug'

# Credit need not fill the window. No further bounds on wire or body.
CREDIT = '''
#[requires(c.free@ + c.held@ + c.pending@ <= 2147483647)]
#[ensures(result == (body@ <= wire@ && wire@ <= c.free@))]
#[ensures(result ==> (^c).free@ + wire@ == c.free@ && (^c).held@ == c.held@ + body@
                     && (^c).pending@ + body@ == c.pending@ + wire@)]
#[ensures(!result ==> ^c == *c)]
'''
SCAN = '''
#[ensures(result.0@ <= input@.len() && result.0@ <= expected@.len())]
#[ensures(result.0@ + result.2@.len() == input@.len())]
'''


def check(work):
    (work / 'Cargo.toml').write_text('''[package]
name = "wire"
version = "0.1.0"
edition = "2021"
[workspace]
[dependencies]
creusot-std = { path = "../creusot-0.16.0/creusot-std" }
''')
    shutil.copy(SRC / 'Cargo.lock', work)
    config = json.loads((HOME / 'data/why3find.json').read_text())
    config['provers'] = ['z3']
    (work / 'why3find.json').write_text(json.dumps(config))
    (work / 'src').mkdir()
    loop = 'while n < input.len()'
    invariant = '#[invariant(n@ <= input@.len() && n@ <= expected@.len())]'
    scan = mutate(item(FRAME, 'magic'), loop, invariant + '\n    ' + loop)
    source = ('#![allow(dead_code, unexpected_cfgs)]\nmod wire { use creusot_std::prelude::*;\n'
              + item(RULES, 'Credit') + CREDIT + item(RULES, 'charge') + SCAN + scan + '\n}\n')
    files = ['verif/wire_rlib/wire/charge.coma', 'verif/wire_rlib/wire/magic.coma']
    for name, rust in [('positive', source), ('charge', mutate(source, 'wire - body', 'wire')),
                       ('magic', mutate(source, 'n + 1..', 'n..'))]:
        (work / 'src/lib.rs').write_text(rust)
        subprocess.run(['cargo', 'creusot', '--only=coma'], cwd=work, check=True)
        run = subprocess.run(['why3find', 'prove', '-j', '2', '--summary', '--no-cache',
                              '--no-autodetect', '--no-autoload', *files], cwd=work,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        print(run.stdout, flush=True)
        if name == 'positive':
            run.check_returncode()
        elif run.returncode != 1 or f'Goal Coma.vc_{name}:' not in run.stdout or '1 unproved file' not in run.stdout:
            raise SystemExit(f'Expected a proof failure for {name}')


if __name__ == '__main__':
    os.environ.update(
        CREUSOT_DATA_HOME=str(HOME / 'data'), CREUSOT_RUSTC=str(BIN / 'creusot-rustc'),
        RUSTUP_HOME=str(HOME / 'rustup'), RUSTUP_TOOLCHAIN='nightly-2026-10-26',
        DUNE_DIR_LOCATIONS=f'why3find:lib:{HOME}/data/share/why3find',
        WHY3CONFIG=str(HOME / 'data/creusot_why3.conf'),
        PATH=f"{HOME}/data/bin:{HOME}/switch/_opam/bin:{BIN}:" + os.environ['PATH'],
    )
    with tempfile.TemporaryDirectory(dir=HOME) as work:
        check(Path(work))
