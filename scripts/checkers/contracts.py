"""Standalone Rust inputs. Keep the bodies verbatim, including inactive Verus annotations.

Select unique items at their original indentation, including inside emitters.
Keep related functions together so the prover checks their internal calls.
Reject missing/duplicate sites; never check a saved translation. Contracts
assume a 64-bit target and library specs, not termination or allocation.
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
WS = ROOT / 'crates/ritsu-ws/src'
FRAME = HTTP / 'h2/frame_bytes.rs'
RULES = HTTP / 'h2/streams/rules.rs'


def item(path, name):
    # Also accept a single-line function, constant or tuple struct.
    pattern = (rf'^( *)(?:pub(?:\(\w+\))? )?(?:fn|enum|struct|const) {name}\b'
               rf'(?:[^\n]*[;}}]$|.*?^\1}}$)')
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

# Additional groups: source items needed for types/constants, then contracts.
# Methods are selected individually and reattached to their production type.
CONTROL = '(o==Opcode::Close || o==Opcode::Ping || o==Opcode::Pong)'
TICK = ('fn(MissedTick[@s], p:u128, l:u128) -> (bool[s!=MissedTick::Burst], '
        'u128[if s==MissedTick::Skip {p-l%p} else {p}]) requires p>0')
WIDE = {
    HTTP / 'framing.rs': (('Chunk', 'LineStep'), {
        'extension_total': ('fn(p:usize, n:usize, cap:usize) -> Option<usize{v:v==p+n && v<=cap}>', 'total <= limit', 'total >= limit'),
        'accumulate': ('fn(t:u64, r:u64, d:u64) -> Option<u64{v:v==t*r+d}>', 'base.checked_add(digit)', 'base.checked_add(0)'),
        'append_digit': ('fn(t:u64, b:u8, r:u64) -> Option<u64{v:(48<=b && b<=57 && v==t*r+b-48) || (r==16 && 65<=b && b<=70 && v==t*r+b-55) || (r==16 && 97<=b && b<=102 && v==t*r+b-87)}>', "byte - b'a' + 10", "byte - b'a' + 11"),
        'number': ('fn(&[u8][@n], u64) -> Option<u64{v:n>0}>', 'input[i]', 'input[i+1]'),
        'chunk_prefix': ('fn(&[u8][@n]) -> {k. (Option<u64{v:k>0}>, usize[k]) | k<=n}', "input[i] != b';'", "input[i+1] != b';'"),
        'take': ('fn(&[u8][@n], p:&strg u64[@l], m:usize) -> &[u8]{k:k<=n && k<=l && k<=m} ensures p:u64{v:v<=l}', 'input.len(), left, max)]', 'input.len(), left, max) + 1]'),
        'chunk_data': ('fn(&[u8][@n], l:u64, m:usize) -> (&[u8]{k:k<=n && k<=l && k<=m}, Chunk)', 'remaining, max', 'remaining, input.len()'),
        'is_text': ('fn(b:u8) -> bool[b==9 || (b>=32 && b!=127)]', 'byte != 0x7f', 'byte != 0xff'),
        'line_byte': ('fn(buf:&strg Vec<u8>[@b], &mut bool, u8, cap:usize) -> LineStep ensures buf:Vec<u8>{n:b<=n && (b<=cap => n<=cap)}', 'bytes.len() >= limit', 'bytes.len() > limit'),
        'scan_line': ('fn(buf:&strg Vec<u8>[@b], &mut bool, &[u8][@n], cap:usize) -> (usize{v:v<=n}, LineStep) requires b<=cap ensures buf:Vec<u8>', 'input[i]', 'input[i+1]'),
        'head_line': ('fn(buf:&strg Vec<u8>[@b], &mut bool, &[u8][@n], limit:usize, total:&strg usize[@t], cap:usize) -> Option<(usize{v:v<=n && t+v<=cap}, LineStep)> requires b<=limit ensures buf:Vec<u8>, total:usize{v:t<=v && (t<=cap => v<=cap)}', '&input[..len]', 'input'),
    }),
    HTTP / 'plain.rs': ((), {
        'copy_plain': ('fn(buf:&strg Vec<u8>[@b], &[u8][@n], cap:usize) -> usize{v:v<=n && b+v<=cap} requires b<=cap ensures buf:Vec<u8>', '&input[n..n + 8]', '&input[n..n + 9]'),
    }),
    HTTP / 'packed.rs': (('PREFIX',), {
        'is_token': ('fn(&[u8][@n]) -> bool{v:v => n>0}', 'bytes[i]', 'bytes[i+1]'),
        'trimmed': ('fn(&[u8][@n]) -> {k. (&[u8][k], usize{v:k+v<=n})}', 'bytes[end - 1]', 'bytes[end]'),
        'trim': ('fn(&[u8][@n]) -> &[u8]{v:v<=n}', 'trimmed(bytes).0', '&bytes[..bytes.len()+1]'),
        'bytes': ('fn(u32) -> [u8; 4]', '(n % 256) as u8', '(n + 1) as u8'),
        'prefix': ('fn(e:usize, n:usize, v:usize) -> Option<[u8; _]> requires n<=e && v<=e', 'a[3]', 'a[entry]'),
    }),
    HTTP / 'h2/hpack/bounds.rs': (('Slot',), {
        'accumulate': ('fn(n:usize, d:u64, p:u64) -> Option<usize{v:v==n+d*p}>', 'n.checked_add(part as usize)', 'n.checked_add(0)'),
        'integer': ('fn(&[u8][@n], u8) -> Option<(usize, usize{k:1<=k && k<=n && k<=10})>', 'i < 10 && i < input.len()', 'i <= 10 && i < input.len()'),
    }),
    RULES: ((), {
        'debit': ('fn(c:&strg i64[@a], s:&strg i64[@b], n:u32) -> bool[n==0 || (n<=a && n<=b)] ensures c:i64[if n==0 || (n<=a && n<=b) {a-n} else {a}], s:i64[if n==0 || (n<=a && n<=b) {b-n} else {b}]', '*conn -= amount', '*conn -= 0'),
        'adjust': ('fn(w:&strg i64[@p], a:u32, r:u32) -> bool requires -2147483647<=p && p<=2147483647 ensures w:i64{v:v==p || v==p+a-r}', '*window = next', '*window = 0'),
    }),
    WS / 'frame/rules.rs': (('Role', 'Opcode', 'ProtocolError', 'MAX_CONTROL_PAYLOAD'), {
        'Opcode::bits': ('fn(Opcode[@o]) -> u8{v:v<=10 && (o==Opcode::Continuation => v==0)}', 'Self::Pong => 0xa', 'Self::Pong => 0xb'),
        'Opcode::is_control': (f'fn(Opcode[@o]) -> bool[{CONTROL}]', 'Self::Close | Self::Ping | Self::Pong', 'Self::Close | Self::Ping'),
        'layout': (f'fn(u8, Role, Opcode[@o]) -> Result<(bool, u8{{v:{CONTROL} => v<=125}}, usize{{v:v==2 || v==4 || v==10}}), ProtocolError>', '127 => 8', '127 => 9'),
        'admit': (f'fn(s:u8, n:u64, Opcode[@o], b:usize, f:usize, m:usize) -> Result<usize{{v:v==n && v<9223372036854775808 && (s==126 => v>=126) && (s==127 => v>=65536) && (!{CONTROL} => v<=f && v+(if o==Opcode::Continuation {{b}} else {{0}})<=m)}}, ProtocolError> requires b<=m', 'Opcode::Continuation => before', 'Opcode::Continuation => 0'),
    }),
    IO / 'ring_steps.rs': ((), {
        'can_fence': ('fn(t:usize, c:usize, p:usize) -> bool[c==t && p==0]', 'pending == 0', 'pending <= 1'),
        'witnessed': ('fn(a:bool, t:u64, r:i32) -> bool[a && t==u64::MAX && r==0]', 'result == 0', 'result >= 0'),
        'replacement_due': ('fn(a:bool, s:&strg u8[@n]) -> bool[a && n==1] ensures s:u8[if a && n>0 {n-1} else {n}]', '*scans -= 1', '*scans -= 2'),
    }),
    IO / 'ring_budget_steps.rs': ((), {
        'valid_depth': ('fn(s:usize) -> bool[0<s && s<=256]', 'slots <= 256', 'slots < 256'),
        'take_slots': ('fn(f:&strg usize[@b], n:usize) -> bool[0<n && n<=b] ensures f:usize[if 0<n && n<=b { b-n } else { b }]', '*free -= n', '*free -= 0'),
        'refund_slots': ('fn(f:&strg usize[@b], n:usize) requires b+n<=usize::MAX ensures f:usize[b+n]', '*free += n', '*free += 0'),
    }),
    IO / 'io/interval.rs': ((), {
        'MissedTick::advance': (TICK, 'advance_tick(self,', 'advance_tick(MissedTick::Burst,'),
    }),
    IO / 'io/interval_steps.rs': (('MissedTick',), {
        'advance_tick': (TICK, 'period - late % period', 'late % period'),
    }),
    IO / 'io/timer_steps.rs': ((), {
        'new_stamp': ('fn(p:u64) -> Option<u64{v:v==p+1}>', 'Some(previous+1)', 'Some(previous)'),
    }),
    IO / 'time/rate_steps.rs': ((), {
        'uncontended': ('fn(n:usize) -> bool[n==0]', 'waiting == 0', 'waiting <= 1'),
        'refill': ('fn(t:u32, c:u32, p:u128) -> (u32[if t+p>=c { c } else { t+p }], bool[t+p>=c]) requires t<=c', 'periods >= (capacity - tokens)', 'periods > (capacity - tokens)'),
        'charge': ('fn(t:u32, n:u32) -> Result<u32[t-n], u32{v:0<v && t+v==n}>', 'tokens - request', 'tokens'),
    }),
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
        'grant_due': ('#[ensures(result == (c.free == 0 || 2 * c.pending as u64 >= window as u64))]', '>= window', '> window'),
    },
    FRAME: {
        'advance': ('''#[requires(*pos <= len)]
            #[ensures(result == (n <= len - old(*pos)))]
            #[ensures(*pos <= len)]
            #[ensures(result ==> *pos == old(*pos) + n)]
            #[ensures(!result ==> *pos == old(*pos))]''', '*pos += n', '*pos += 0'),
    },
    HTTP / 'framing.rs': {
        'chunk_start': ('''#[ensures(matches!(result, Chunk::Trailers) == (size == 0))]
            #[ensures(size > 0 ==> matches!(result, Chunk::Data(n) if n == size))]''', 'Chunk::Data(size)', 'Chunk::Data(0)'),
        'chunk_delimiter': ('''#[ensures(matches!(result, Some(Chunk::DataEnd(true))) == (!seen && byte == 13))]
            #[ensures(matches!(result, Some(Chunk::Size)) == (seen && byte == 10))]
            #[ensures(matches!(result, None) == ((!seen || byte != 10) && (seen || byte != 13)))]''', 'Chunk::DataEnd(true)', 'Chunk::DataEnd(false)'),
        'consistent': ('#[ensures(result == (matches!(previous, None) || matches!(previous, Some(n) if n == value)))]', 'length == value', 'length != value'),
        'head_part': ('''#[ensures(matches!(result, HeadPart::End) == (started && empty))]
            #[ensures(matches!(result, HeadPart::Field) == (started && !empty))]
            #[ensures(matches!(result, HeadPart::LeadingBlank) == (!started && empty && skip_blank && total == 2))]''', 'total == 2', 'total <= 2'),
    },
    WS / 'port_steps.rs': {
        'stale': ('#[ensures(result == (deadline_changed || before != after))]', 'deadline_changed ||', 'deadline_changed &&'),
    },
    HTTP / 'h2/hpack/bounds.rs': {
        'slot': ('''#[ensures(matches!(result, Some(Slot::Static(i)) if (i < 61 && index == i + 1)) == (index > 0 && index <= 61))]
            #[ensures(index >= 62 ==> matches!(result, Some(Slot::Dynamic(i)) if (i < count && i == index - 62)) == (index - 62 < count))]
            #[ensures(matches!(result, None) == (index == 0 || (index >= 62 && index - 62 >= count)))]''', 'index - 62 < count', 'index - 62 <= count'),
    },
}

PRUSTI_TYPES = {RULES: ('Credit',), HTTP / 'framing.rs': ('Chunk', 'HeadPart'),
                HTTP / 'h2/hpack/bounds.rs': ('Slot',)}


def flux_groups():
    groups = {p: ((), f) for p, f in FLUX.items()}
    groups[HTTP / 'field_line.rs'] = (('FieldError',), FLUX[HTTP / 'field_line.rs'])
    for path, (types, contracts) in WIDE.items():
        groups[path] = (types, {**FLUX.get(path, {}), **contracts})
    return groups


def source(tool, defect=None):
    flux = tool == 'flux'
    if flux:
        text = '#![flux::opts(check_overflow = "strict")]\nextern crate flux_core;\nextern crate flux_alloc;\n'
        groups = flux_groups()
    else:
        text = 'extern crate prusti_contracts;\n'
        groups = {p: (PRUSTI_TYPES.get(p, ()), f) for p, f in PRUSTI.items()}
        if defect:
            # These contracts do not call one another. Keep the mutant's types
            # and contract, but do not restart Viper for the unrelated bodies.
            path, name = defect
            groups = {path: (groups[path][0], {name: PRUSTI[path][name]})}
    modules = {}
    for path, (types, functions) in groups.items():
        module = {
            WS / 'frame/rules.rs': 'frame_rules', IO / 'io/cursor.rs': 'copy_steps',
            IO / 'io/interval.rs': 'interval_steps',
        }.get(path, path.stem)
        body_text = ''
        for name in types:
            derive = {'Opcode': '#[derive(Clone, Copy)]\n#[flux::reflect]\n',
                      'MissedTick': '#[derive(Default)]\n#[flux::reflect]\n'}
            body_text += derive.get(name, '') + item(path, name) + '\n'
        for name, (contract, before, after) in functions.items():
            owner, _, method = name.rpartition('::')
            body = item(path, method)
            if defect == (path, name):
                body = mutate(body, before, after)
            if owner:
                body_text += f'impl {owner} {{\n'
            body_text += (f'#[flux::sig({contract})]' if flux else contract) + '\n' + body + '\n'
            if owner:
                body_text += '}\n'
        modules[module] = modules.get(module, '') + body_text
    imports = '' if flux else 'use prusti_contracts::*;\n'
    return text + ''.join(f'mod {name} {{\n{imports}{body}}}\n' for name, body in modules.items())


def check(tool):
    home = ROOT / '.tools/deductive' / tool
    os.environ['RUSTUP_HOME'] = str(home / 'rustup')
    if tool == 'flux':
        os.environ['FLUX_SYSROOT'] = str(home / 'sysroot')
        os.environ['PATH'] = str(home / 'sysroot/bin') + os.pathsep + os.environ['PATH']
        command = [home / 'sysroot/bin/flux', '--emit=metadata']
        faults = {p: f for p, (_, f) in flux_groups().items()}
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
                print(f'{tool}: rejected {module.relative_to(ROOT)}:{name} defect', flush=True)
        count = sum(map(len, faults.values()))
        print(f'{tool}: {count} production functions checked; {count} planted defects rejected')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tool', choices=('flux', 'prusti'))
    check(parser.parse_args().tool)
