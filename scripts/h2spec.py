"""Run the pinned default (non-strict) suites against the private driver."""
import collections
import contextlib
import hashlib
import json
import os
from pathlib import Path
import platform
import select
import socket
import subprocess
import tarfile
import tempfile
import time
import xml.etree.ElementTree as ET

VERSION = 'v2.6.0'
SHA256 = {
    'linux': '157ee0de702e01ad40e752dbf074b366027e550c8e7504f9450da2809e279318',
    'darwin': '981cb9f90a6f5e36300063022bd4eb7438d3dcf66d63a146a8541359697d1601',
}
COUNTS = {'generic': 44, 'http2': 94, 'hpack': 8}
REPORT = Path('target/h2spec.xml')

# See docs/http2-design.md#h2spec-differences for the per-case decisions.
# h2spec reports expected events followed by the last observed event in <error>.
CREDIT = 'WINDOW_UPDATE Frame (length:4, flags:0x00, stream_id:0)'
EXPECTED = {
    # Read RFC 9113 §5.1's closed-state exception with §§6.1 and 6.4:
    # after peer reset, do not send RST_STREAM. Account DATA and decode
    # HEADERS (RFC 7541 §2.2) without opening another request.
    'http2/5.1/8': (CREDIT,),
    # The initial connection window grant can arrive after the handshake.
    'http2/5.1/9': ('Timeout', CREDIT),
    # Same choice after both END_STREAMs: return connection credit for DATA
    # and preserve the compression context for HEADERS, without a reset.
    'http2/5.1/11': (CREDIT,),
    'http2/5.1/12': ('Timeout', CREDIT),
    # §5.1.1 closes skipped IDs immediately. Treat the lower odd ID as
    # closed (§5.1), not a new stream; only stream 5 gets a response.
    'http2/5.1.1/2': ('DATA Frame (length:5, flags:0x01, stream_id:5)',),
    # RFC 9113 §§5.3.2, 6.2–3 and RFC 9218 §2: no RFC 7540 dependency
    # tree. Ignore self-dependency in HEADERS (reply) and PRIORITY (silent).
    'http2/5.3.1/1': ('DATA Frame (length:5, flags:0x01, stream_id:1)',),
    'http2/5.3.1/2': ('Timeout', CREDIT),
}


REPLY = 'DATA Frame (length:5, flags:0x01, stream_id:1)'
# Case, what it reports when the reply won, its bad frame and the code that a live stream answers.
RACES = (
    # DATA or HEADERS after END_STREAM: STREAM_CLOSED. A closed stream returns the
    # credit of DATA and discards HEADERS.
    ('http2/5.1/5', (REPLY, CREDIT), '000004 00 01 00000001 74657374', 5),
    ('http2/5.1/6', (REPLY,), '000006 01 05 00000001 828684010178', 5),
    ('http2/6.1/2', (REPLY, CREDIT), '000004 00 01 00000001 74657374', 5),
    # A PRIORITY of four bytes: FRAME_SIZE_ERROR.
    ('http2/6.3/2', (REPLY,), '000004 02 00 00000001 80000001', 6),
)


def check(report, status, port):
    counts = collections.Counter()
    differences = {}
    seen = set()
    for suite in ET.parse(report).getroot():
        package = suite.attrib['package']
        for index, case in enumerate(suite.findall('testcase'), 1):
            key = f'{package}/{index}'
            if key in seen:
                raise SystemExit(f'duplicate h2spec case: {key}')
            seen.add(key)
            counts[package.split('/')[0]] += 1
            if len(case):
                issue, = case
                event = issue.text.splitlines()[-1] if issue.tag == 'error' else issue.tag
                differences[key] = event
    # These cases send END_STREAM, then the bad frame in a separate write. The
    # reply can finish first and retire stream 1, where minimal processing (§5.1)
    # answers with no reset: h2spec then reports the last frame it read. Never
    # accept that as evidence of a reset; check_live() asks again below.
    for race, late, _, _ in RACES:
        if differences.get(race) in late:
            print(f'{race}: reply finished first; checking live stream on the wire')
            del differences[race]
    unexpected = any(event not in EXPECTED.get(key, ()) for key, event in differences.items())
    if counts != COUNTS or status != 1 or unexpected or differences.keys() != EXPECTED.keys():
        raise SystemExit(f'h2spec exit={status}, counts={counts}\nactual={differences}\nexpected={EXPECTED}')
    for race, _, frame, reset in RACES:
        check_live(port, race, frame, reset)
    print('Matched all seven expected differences; no skips.')


def fetch(directory):
    system = platform.system().lower()
    machine = platform.machine().lower()
    if machine in ('arm64', 'aarch64') and system == 'linux':
        print(f'Skipping h2spec {VERSION}: no official Linux arm64 release.')
        return None
    if system not in SHA256 or machine not in ('arm64', 'aarch64', 'amd64', 'x86_64'):
        raise SystemExit('Unsupported h2spec platform')
    # Apple silicon runs the official macOS amd64 release under Rosetta.
    url = f'https://github.com/summerwind/h2spec/releases/download/{VERSION}/h2spec_{system}_amd64.tar.gz'
    archive = directory / 'release.tgz'
    subprocess.run(['curl', '-fsSL', '--retry', '3', '--max-time', '60', url, '-o', archive], check=True)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA256[system]:
        raise SystemExit('h2spec archive checksum mismatch')
    binary = directory / 'h2spec'
    with tarfile.open(archive) as release:
        binary.write_bytes(release.extractfile('h2spec').read())
    binary.chmod(0o700)
    return binary


@contextlib.contextmanager
def listener(binary, mode):
    cmd = [binary, '--ignored', '--exact', 'native::h2spec', '--nocapture']
    with subprocess.Popen(cmd, stdout=subprocess.PIPE, env=dict(os.environ, RITSU_TEST_MODE=mode)) as child:
        try:
            deadline = time.monotonic() + 10
            output = b''
            while select.select([child.stdout], [], [], max(0, deadline - time.monotonic()))[0]:
                chunk = os.read(child.stdout.fileno(), 4096)
                if not chunk:
                    break
                output += chunk
                for line in output.split(b'\n')[:-1]:
                    if line.startswith(b'READY '):
                        yield int(line.split()[1])
                        if child.poll() is not None:
                            raise SystemExit('listener exited early')
                        return
            raise SystemExit('listener did not announce readiness')
        finally:
            child.kill()
            child.wait(timeout=5)


def reject(port, request, disabled=False):
    with socket.create_connection(('127.0.0.1', port), timeout=3) as peer:
        data = bytearray()
        try:
            peer.sendall(request)
            while chunk := peer.recv(4096):
                data.extend(chunk)
                if len(data) > 4096:
                    raise SystemExit('unexpected response to rejected input')
        except ConnectionResetError:
            pass
        # An enabled server may send its SETTINGS and window grant before
        # reading the bad preface, then GOAWAY. Never ACK, serve or upgrade.
        while data:
            size = 9 + int.from_bytes(data[:3], 'big')
            if disabled or size > len(data) or data[3] not in (4, 7, 8) or data[4]:
                raise SystemExit(f'unexpected response: {data!r}')
            del data[:size]


def check_live(port, case, frame, code):
    # Replay the case with zero stream credit. The same GET can produce HEADERS
    # but not the final DATA, so the bad frame must hit a live stream.
    with socket.create_connection(('127.0.0.1', port), timeout=3) as peer:
        peer.sendall(b'PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n' + bytes.fromhex(
            '000006 04 00 00000000 0004 00000000 '  # SETTINGS_INITIAL_WINDOW_SIZE
            '000006 01 05 00000001 828684010178'))  # GET http://x/
        with peer.makefile('rb') as wire:
            sent = False
            for _ in range(8):
                header = wire.read(9)
                size = int.from_bytes(header[:3], 'big')
                if len(header) != 9 or size > 16384:
                    raise SystemExit(f'{case}: invalid frame header {header!r}')
                payload = wire.read(size)
                if len(payload) != size:
                    raise SystemExit(f'{case}: short frame')
                if header[3:] == bytes.fromhex('04 00 00000000'):
                    peer.sendall(bytes.fromhex('000000 04 01 00000000'))
                elif header[3] in (4, 8):
                    continue
                elif not sent and header[3:] == bytes.fromhex('01 04 00000001'):
                    peer.sendall(bytes.fromhex(frame))
                    sent = True
                elif sent and header + payload == bytes.fromhex(f'000004 03 00 00000001 {code:08x}'):
                    print(f'{case} live stream: RST_STREAM(1, code {code})')
                    return
                else:
                    raise SystemExit(f'{case}: unexpected frame {header.hex()} {payload[:8].hex()}')
            raise SystemExit(f'{case}: missing RST_STREAM')


def main():
    with tempfile.TemporaryDirectory() as tmp:
        tool = fetch(Path(tmp))
        if tool is None:
            return
        cmd = ['cargo', '+stable', 'test', '--locked', '-p', 'ritsu-compat', '--features', 'hyper',
               '--test', 'h2_driver', '--no-run', '--message-format=json-render-diagnostics']
        messages = subprocess.check_output(cmd, text=True).splitlines()
        binary, = [m['executable'] for m in map(json.loads, messages) if m.get('executable')]
        with listener(binary, 'off') as port:
            reject(port, b'PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n' + bytes.fromhex('000000040000000000'), True)
        head = b'GET / HTTP/1.1\r\nHost: localhost\r\n'
        for mode in ('prior-knowledge', 'public-prior-knowledge'):
            with listener(binary, mode) as port:
                reject(port, head + b'\r\n')
                reject(port, head + b'Connection: Upgrade, HTTP2-Settings\r\nUpgrade: h2c\r\nHTTP2-Settings: AAMAAABk\r\n\r\n')
                print(f'D10 cleartext checks passed ({mode})', flush=True)
                report = REPORT if mode == 'prior-knowledge' else REPORT.with_stem('h2spec-public')
                report.parent.mkdir(exist_ok=True)
                report.unlink(missing_ok=True)
                result = subprocess.run([tool, *COUNTS, '-p', str(port), '-j', report], timeout=90)
                check(report, result.returncode, port)


if __name__ == '__main__':
    main()
