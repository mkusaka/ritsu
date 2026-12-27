#!/usr/bin/env python3
"""Verify production Handle methods against a checked process stand-in."""
import os
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = (ROOT / 'crates/ritsu/src/process.rs').read_text()
ORPHAN = (ROOT / 'crates/ritsu/src/process/orphan.rs').read_text()
TEMPLATE = (ROOT / 'crates/ritsu/proofs/process.rs').read_text()


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"expected exactly one {old}")
    return text.replace(old, new)


def block(signature, source=SOURCE):
    # Match full methods. Reject unrecognized formatting instead of
    # accidentally verifying only the first part of a method.
    header = '\n    ' + signature + ' {'
    if source.count(header) != 1:
        raise ValueError(f"expected unique {signature}")
    tail = source.split(header, 1)[1]
    depth = 1
    for token in re.finditer(r'//[^\n]*|"(?:\\.|[^"\\])*"|[{}]', tail):
        depth += (token[0] == '{') - (token[0] == '}')
        if not depth:
            return '{' + tail[:token.end()]
    raise ValueError(f"unclosed {signature}")


def project():
    types = SOURCE[SOURCE.index('enum State {'):SOURCE.index('impl Handle {')]
    running = block('fn running(&mut self) -> Option<&mut std::process::Child>')
    wait = block('fn try_wait(&mut self) -> io::Result<Option<ExitStatus>>')
    kill = block('fn kill(&mut self) -> io::Result<()>')
    signal = block('fn signal(&mut self, signal: rustix::process::Signal) -> io::Result<()>')
    send = block('pub fn send_signal(&mut self, kind: SignalKind) -> io::Result<()>')
    # test_kill_process sends nothing.
    if len(re.findall(r'(?<!test_)kill_process\(', SOURCE)) != 1 or 'kill_process(' in ORPHAN:
        raise ValueError("review named signal paths")
    group = block('fn signal_group(&mut self, signal: rustix::process::Signal) -> io::Result<()>')
    killgroup = block('fn kill_group(&mut self)')
    if SOURCE.count('kill_process_group(') != 1 or SOURCE.count('signal_led_group(') != 2:
        raise ValueError("review group signal paths")
    pid = block('pub fn id(&self) -> Option<u32>')
    observe = block('pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>>')
    start = block('pub fn start_kill(&mut self) -> io::Result<()>')
    request = block('pub async fn kill(&mut self) -> io::Result<()>')
    waiting = block('pub async fn wait(&mut self) -> io::Result<ExitStatus>')
    drop = block('fn drop(&mut self)')
    sweep = block('fn sweep(&mut self)', ORPHAN)
    retention = re.fullmatch(r'\{\s*self\.children\s*\.retain_mut\(\|child\| (.+)\);\s*\}', sweep)
    if not retention or ORPHAN.count('.kill(') or SOURCE.count('process.kill(') != 1:
        raise ValueError("review reaping and signalling paths")

    if not re.search(r'orphan::adopt\(process\);\s*}\s*}\s*}$', drop):
        raise ValueError("orphan handoff must be in tail position")

    types = replace_once(types, 'ExitStatus', 'u8')
    types = replace_once(types, 'std::process::Child', 'Process')
    wait = replace_once(wait, 'io::Error::other("the child was reaped elsewhere")', '()')
    wait = replace_once(wait, 'self.running()', '(' + running + ')')
    kill = replace_once(kill, 'self.running()', '(' + running + ')')
    kill = replace_once(kill, 'self.try_wait()?;', 'if self.try_wait().is_err() {return Err(());}')
    signal = replace_once(signal, 'use rustix::process::{kill_process, Pid};', '')
    signal = replace_once(signal, 'self.running()', '(' + running + ')')
    signal = replace_once(signal, 'self.try_wait()?;', 'if let Err(())=self.try_wait() {return Err(());}')
    signal = replace_once(signal, 'Ok(kill_process(Pid::from_child(process), signal)?)',
                          'process.signal(signal)')
    group = replace_once(group, 'self.running()', '(' + running + ')')
    group = replace_once(group, 'io::ErrorKind::InvalidInput.into()', '()')
    group = replace_once(group, 'io::ErrorKind::NotFound.into()', '()')
    group = replace_once(group, 'signal_led_group(process, signal)', 'process.signal_led_group(signal)')
    killgroup = replace_once(killgroup, '#[cfg(any(target_os = "linux", target_os = "macos"))]', '')
    killgroup = replace_once(killgroup, 'rustix::process::Signal::KILL', '9')
    send = replace_once(send, 'rustix::process::Signal::from_named_raw(kind.as_raw())\n'
                        '            .ok_or(io::ErrorKind::InvalidInput)?',
                        'match kind {Some(s)=>s,None=>return Err(())}')
    pid = replace_once(pid, 'self.handle.process.as_ref().map(|process| process.id())',
                       'match self.handle.process.as_ref() {Some(p)=>Some(p.pid),None=>None}')
    # Stop the first loop iteration at the watcher branch. Ok(None)
    # denotes entry to that branch, not an actual Poll::Pending.
    cut = 'if let Some(watcher) = &mut self.watcher {'
    if waiting.count(cut) != 1:
        raise ValueError("review watcher boundary")
    first = replace_once(waiting.split(cut)[0], 'loop {', '')
    first = replace_once(first, 'self.try_wait()?', '(match self.try_wait() {Ok(s)=>s,Err(e)=>return Err(e)})')
    first = replace_once(first, 'return Ok(status);', 'return Ok(Some(status));') + 'Ok(None)\n    }'
    request = replace_once(request, 'self.start_kill()?;', 'if self.start_kill().is_err() {return Err(());}')
    request = replace_once(request, 'self.wait().await.map(drop)', 'self.first_wait()')
    drop = replace_once(drop, 'orphan::adopt(process);', 'return Some(process);')
    parts = {'TYPES': types, 'WAIT': wait, 'KILL': kill, 'DROP': drop[:-1] + 'None\n    }',
             'OBSERVE': observe, 'PID': pid, 'START': start, 'REQUEST': request, 'FIRST': first,
             'GROUP': group, 'ENDGROUP': killgroup, 'SIGNAL': signal, 'SEND': send, 'SWEEP': '{' + retention[1] + '}'}
    code = TEMPLATE
    for key, val in parts.items():
        code = replace_once(code, '// ' + key, val)
    return code


def check(path, code):
    path.write_text(code)
    verus = os.getenv('VERUS', '.tools/verus-x86-linux/verus')
    subprocess.run([verus, path], check=True)
    controls = [
        ('if self.try_wait().is_err() {return Err(());}', '', 'precondition not satisfied', 'process.kill()'),
        ('if let Err(())=self.try_wait() {return Err(());}', '', 'precondition not satisfied', 'process.signal(signal)'),
        ('self.handle.signal(signal)', 'self.handle.signal(0)', 'postcondition not satisfied', 'post_signal(sig)'),
        ('if self.start_kill().is_err() {return Err(());}', '', 'postcondition not satisfied', 'request_step()'),
        # The leader is reaped before its group is killed.
        ('self.kill_group();\n            let _ = self.kill();', 'let _ = self.kill();\n            self.kill_group();',
         'postcondition not satisfied', 'final(self)==q'),
        ('self.watcher = None;', '', 'postcondition not satisfied', 'observed()'),
        ('self.state = State::Lost;', '', 'postcondition not satisfied', 'out==old(self).status()'),
        ('matches!(child.try_wait(), Ok(None))', 'true', 'postcondition not satisfied', 'keep=='),
    ]
    for before, after, failure, site in controls:
        path.write_text(replace_once(code, before, after))
        run = subprocess.run([verus, path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if not run.returncode or failure not in run.stdout or site not in run.stdout:
            raise RuntimeError(f"unexpected mutation result for {before}\n{run.stdout}")
        print(f"Rejected mutation of {before}")


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(dir=ROOT / '.tools') as temp:
        check(Path(temp) / 'handle.rs', project())
