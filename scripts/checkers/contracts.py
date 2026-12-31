"""Standalone Rust inputs. Keep the bodies verbatim, including inactive Verus annotations.

Only select free items ending with a brace at their original indentation. For the
I/O macros this selects the entire set of functions inside the emitter. Reject
missing/duplicate sites; never check a saved translation. Contracts assume a
64-bit target and the verifier's library specs, not termination or allocation.
"""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts'))
from mutate import mutate  # noqa: E402 - share the production-only mutation check

HTTP = ROOT / 'crates/ritsu-http-proto/src'
IO = ROOT / 'crates/ritsu/src'
FRAME = HTTP / 'h2/frame_bytes.rs'
RULES = HTTP / 'h2/streams/rules.rs'


def item(path, name):
    pattern = rf'^( *)(?:pub(?:\(\w+\))? )?(?:fn|enum|struct) {name}\b.*?^\1}}$'
    match, = re.finditer(pattern, path.read_text(), re.MULTILINE | re.DOTALL)
    return match.group()


# Each row: signature, then a single independent planted defect in that body.
FLUX = {
    FRAME: {
        'size': ('fn(&[u8]{n:n>=3}, l:usize) -> Option<usize{v:v<=l && v<=16777215}>', 'header[2]', 'header[3]'),
        'fragment': ('fn(&[u8][@n], p:usize, t:usize) -> Option<&[u8][n-p-t]>', 'prefix..', '0..'),
        'take': ('fn(&[u8][@n], r:usize) -> {k. (usize[k], &[u8][n-k]) | k<=n && k<=r}', 'input[n..]', 'input[0..]'),
        'magic': ('fn(&[u8][@n], &[u8][@m]) -> {k. (usize[k], bool, &[u8][n-k]) | k<=n && k<=m}', 'expected[n]', 'expected[n+1]'),
        'gather': ('fn(buf:&strg Vec<u8>[@b], &[u8][@n], e:usize) -> (usize{v:v<=n && v+b<=e}, &[u8]) requires b<=e ensures buf:Vec<u8>', 'end - buf.len()', 'end'),
        'advance': ('fn(p:&strg usize[@i], n:usize, len:usize) -> bool[i+n<=len] requires i<=len ensures p: usize{v:v<=len}', 'n > len', 'n >= len'),
        'pending': ('fn(&[u8][@n], i:usize) -> &[u8][n-i] requires i<=n', 'pos..', '0..'),
    },
    HTTP / 'h2/hpack/bounds.rs': {
        'charge': ('fn(u:usize, c:usize, n:usize, v:usize, l:usize) -> Option<usize{b:b==u+n+v+32 && b<=l && c<100 && n+v<=8192}>', 'count >= 100', 'count > 100'),
    },
    HTTP / 'field_line.rs': {
        'field_colon': ('fn(&[u8][@n], f:usize, l:usize) -> Result<usize{v:v<n && f<l}, FieldError>', 'fields >= limit', 'fields > limit'),
    },
    HTTP / 'packed.rs': {
        'number': ('fn(&[u8][@n], i:usize) -> usize{v:v<=4294967295} requires i+4<=n', 'at + 3', 'at + 4'),
    },
    HTTP / 'framing.rs': {
        'body_window': ('fn(a:usize, p:&strg u64[@l], m:usize) -> usize{v:v<=a && v<=m && v<=l} ensures p:u64{r:r<=l}', 'available < max', 'available > max'),
    },
    IO / 'ring_steps.rs': {
        'consumed_prefix': ('fn(t:usize, p:usize) -> usize{v:v<=t && (p<=t => v+p==t) && (p>t => v==t)}', 'pending <= total', 'pending < total'),
        'data_tag': ('fn(e:u64, i:usize) -> Option<u64{v:v==e*256+i && v<u64::MAX && i<256}>', 'index >= 256', 'index > 256'),
        'data_index': ('fn(t:u64) -> usize{v:v<256 && v==t%256}', '% 256', '% 257'),
    },
    IO / 'io/cursor.rs': {
        'advance': ('fn(b:usize, e:usize, n:usize) -> Option<usize{v:v==b+n && v<=e}>', 'begin+n', 'begin'),
    },
    IO / 'io/copy_steps.rs': {
        'room': ('fn(c:usize, t:u64, l:u64) -> usize{v:v<=c && v+t<=l} requires t<=l', 'limit-total', 'limit'),
        'write_boundary': ('fn(s:usize, e:usize, t:u64, l:u64) -> usize{v:v>=s && v<=e && v-s+t<=l} requires s<=e && t<=l', 'end-start', 'end'),
        'commit_write': ('fn(s:&strg usize[@i], e:usize, t:&strg u64[@u], n:usize) -> bool requires i<=e ensures s:usize{v:i<=v && v<=e}, t:u64{v:v>=u}', '*start=next', '*start=0'),
    },
    IO / 'io/window_steps.rs': {
        'window_start': ('fn(i:usize, s:usize) -> usize[i-s] requires s<=i', 'initialized-size', 'initialized'),
        'exposed': ('fn(&[u8][@n], s:usize) -> &[u8][s] requires s<=n', 'split_at(start).1', 'split_at(start).0'),
        'exposed_mut': ('fn(&mut [u8][@n], s:usize) -> &mut [u8][s] requires s<=n', '(_,body)', '(body,_)'),
    },
}

# Non-aliasing mutable references and the connection's initial credit bound
# are premises. Check overflow as well as the state visible when a loan ends.
CREDIT = '#[requires(c.free as u64 + c.held as u64 + c.pending as u64 <= 2147483647)]\n'
PRUSTI = {
    RULES: {
        'lower': ('#[ensures(result <= old_cut && result <= last && (result == old_cut || result == last))]', 'last < old_cut', 'last > old_cut'),
        'matches': ('#[ensures(result == (owner == connection && live == requested))]', '&& live', '|| live'),
        'claim': ('''#[ensures(result == (id > old(*high) && id <= 2147483647 && id % 2 == 1))]
            #[ensures(result ==> *high == id)]
            #[ensures(!result ==> *high == old(*high))]''', 'id <= *high', 'id < *high'),
        'release_count': ('''#[requires(held <= received)]
            #[ensures(result <= held)]
            #[ensures((through > received || through <= received - held) ==> result == 0)]
            #[ensures((received-held <= through && through <= received) ==> received-held+result == through)]''', 'through > received', 'through >= received'),
        'charge': (CREDIT + '''#[ensures(result == (body <= wire && wire <= old(c.free)))]
            #[ensures(result ==> c.free + wire == old(c.free) && c.held == old(c.held) + body && c.pending + body == old(c.pending) + wire)]
            #[ensures(!result ==> c.free == old(c.free) && c.held == old(c.held) && c.pending == old(c.pending))]''', 'wire - body', 'wire'),
        'release': (CREDIT + '''#[requires(n <= c.held)]
            #[ensures(c.free == old(c.free) && c.held + n == old(c.held) && c.pending == old(c.pending) + n)]''', 'c.pending += n', 'c.pending += 0'),
        'grant': (CREDIT + '''#[ensures(result == old(c.pending) && c.pending == 0)]
            #[ensures(c.free == old(c.free) + result && c.held == old(c.held))]''', 'c.pending = 0', 'c.pending = n'),
    },
    FRAME: {
        'advance': ('''#[requires(*pos <= len)]
            #[ensures(result == (n <= len - old(*pos)))]
            #[ensures(*pos <= len)]
            #[ensures(result ==> *pos == old(*pos) + n)]
            #[ensures(!result ==> *pos == old(*pos))]''', '*pos += n', '*pos += 0'),
    },
}


def source(tool, defect=None):
    flux = tool == 'flux'
    if flux:
        text = '#![flux::opts(check_overflow = "strict")]\nextern crate flux_core;\nextern crate flux_alloc;\n'
        text += 'mod contracts {\n' + item(HTTP / 'field_line.rs', 'FieldError') + '\n'
    else:
        text = 'extern crate prusti_contracts;\nmod contracts { use prusti_contracts::*;\n'
        text += item(RULES, 'Credit') + '\n'
    for path, functions in (FLUX if flux else PRUSTI).items():
        if path == FRAME and flux:
            text += 'mod frame {\n'
        for name, (contract, before, after) in functions.items():
            body = item(path, name)
            if defect == (path, name):
                body = mutate(body, before, after)
            text += (f'#[flux::sig({contract})]' if flux else contract) + '\n' + body + '\n'
        if path == FRAME and flux:
            text += '}\n'
    return text + '}\n'


def check(tool):
    home = ROOT / '.tools/deductive' / tool
    os.environ['RUSTUP_HOME'] = str(home / 'rustup')
    if tool == 'flux':
        os.environ['FLUX_SYSROOT'] = str(home / 'sysroot')
        os.environ['PATH'] = str(home / 'sysroot/bin') + os.pathsep + os.environ['PATH']
        command = [home / 'sysroot/bin/flux', '--emit=metadata']
        faults = FLUX
        diagnostic = r'error\[E0999\]: (refinement type error|arithmetic operation may|assertion might fail)'
    else:
        os.environ['PRUSTI_CHECK_OVERFLOWS'] = 'true'
        command = [home / 'prusti-rustc']
        faults = PRUSTI
        diagnostic = r'error: \[Prusti: verification error\] (postcondition might not hold|assertion might fail)'
    command += ['--crate-type=lib', '--edition=2021', '-Adead_code', 'contracts.rs']
    with tempfile.TemporaryDirectory() as work:
        path = Path(work) / 'contracts.rs'
        path.write_text(source(tool))
        subprocess.run(command, cwd=work, check=True)
        for module, functions in faults.items():
            for name in functions:
                path.write_text(source(tool, (module, name)))
                run = subprocess.run(command, cwd=work, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                if run.returncode != 1 or not re.search(diagnostic, run.stdout):
                    raise SystemExit(f'Expected proof failure for {module.name}:{name}\n{run.stdout}')
                print(f'{tool}: rejected {module.name}:{name} defect', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tool', choices=('flux', 'prusti'))
    check(parser.parse_args().tool)
