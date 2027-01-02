"""Check the experimental HTTP server with an independent curl client."""
import contextlib
import pathlib
import re
import select
import subprocess
import sys
import tempfile


@contextlib.contextmanager
def listening(*args):
    with subprocess.Popen(args, stdout=subprocess.PIPE, text=True) as proc:
        try:
            if not select.select([proc.stdout], [], [], 10)[0]:
                raise TimeoutError(args[0])
            line = proc.stdout.readline()
            assert '127.0.0.1:' in line, line
            yield [int(port) for port in re.findall(r'127\.0\.0\.1:(\d+)', line)]
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise


def request(mode, version, url, expected, *args, status=200):
    result = subprocess.check_output([
        'curl', '--noproxy', '*', '--max-time', '10', '--fail', '--silent', '--show-error',
        '--write-out', '\n%{http_version} %{http_code}', mode, *args, url,
    ])
    assert result == expected + f'\n{version} {status}'.encode(), (mode, url, result)


def main(examples, demo):
    if not __debug__:
        raise RuntimeError('The interoperability check requires Python assertions')
    curl = subprocess.check_output(['curl', '--version'], text=True)
    assert any('HTTP2' in line.split() for line in curl.splitlines() if line.startswith('Features:')), curl
    for mode, version, prior in [('--http1.1', '1.1', []), ('--http2-prior-knowledge', '2', ['--h2-prior-knowledge'])]:
        with listening(examples / 'hello_server', '127.0.0.1:0', '30', *prior) as [port]:
            request(mode, version, f'http://127.0.0.1:{port}/echo', b'hello', '--data-binary', 'hello')
        with listening(examples / 'kv_server', '127.0.0.1:0', *prior) as [port]:
            url = f'http://127.0.0.1:{port}/kv/key'
            request(mode, version, url, b'', '--request', 'PUT', '--data-binary', 'value', status=201)
            request(mode, version, url, b'value')
        with listening(examples / 'requests', 'h2c' if prior else 'http1', '0') as [port]:
            request(mode, version, f'http://127.0.0.1:{port}/echo', b'world', '--data-binary', 'world')
    with tempfile.TemporaryDirectory() as directory:
        root = pathlib.Path(directory)
        cert, key = root / 'cert.pem', root / 'key.pem'
        subprocess.run([
            'openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=localhost',
            '-addext', 'subjectAltName=DNS:localhost', '-keyout', key, '-out', cert, '-days', '1',
        ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        with listening(demo, '--http', '127.0.0.1:0', '--https', '127.0.0.1:0',
                       '--tls-cert', cert, '--tls-key', key, '--data', root / 'data') as [plain, tls]:
            request('--http1.1', '1.1', f'http://127.0.0.1:{plain}/healthz', b'ok\n')
            for mode, version in [('--http1.1', '1.1'), ('--http2', '2'), ('--no-alpn', '1.1')]:
                url = f'https://localhost:{tls}/pastes/curl'
                trust = ('--cacert', cert, '--resolve', f'localhost:{tls}:127.0.0.1')
                request(mode, version, url, b'curl\n', *trust, '--request', 'PUT', '--data-binary', 'paste', status=201)
                request(mode, version, url, b'paste', *trust)
                request(mode, version, url, b'', *trust, '--request', 'DELETE', status=204)
    print('curl HTTP/1.1, prior knowledge, TLS ALPN, and no ALPN passed')


if __name__ == '__main__':
    main(*map(pathlib.Path, sys.argv[1:]))
