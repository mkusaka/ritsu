#!/usr/bin/env bash
# Mix public application traffic on a single CI host; the demo also runs child hooks.
set -euo pipefail
cd "$(dirname "$0")/.."
seconds=${1:-3600}
[[ $seconds =~ ^[1-9][0-9]*$ ]]
export CARGO_TARGET_DIR="$PWD/target"
redis=(cargo +stable build --release --locked --manifest-path examples/mini-redis/Cargo.toml)
"${redis[@]}" --bins --examples
cargo +stable build --release --locked -p ritsu --example soak
cargo +stable test --release --locked -p ritsu-demo --features service --no-run

pids=()
cleanup() {
    for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
}
trap cleanup EXIT
target/release/mini-redis-server &
server=$!
pids+=("$server")
python3 - "$((seconds + 180))" <<'PY' &
import socket
import sys
import time

for attempt in range(50):
    try:
        sock = socket.create_connection(('127.0.0.1', 6379), timeout=2)
        break
    except OSError:
        time.sleep(0.1)
else:
    raise SystemExit('Mini-Redis did not listen')
with sock, sock.makefile('rb') as replies:
    until = time.monotonic() + int(sys.argv[1])
    n = 0
    while time.monotonic() < until:
        value = str(n).encode()
        sock.sendall(b'*3\r\n$3\r\nSET\r\n$4\r\nsoak\r\n$' + str(len(value)).encode() + b'\r\n' + value + b'\r\n' +
                     b'*2\r\n$3\r\nGET\r\n$4\r\nsoak\r\n')
        assert replies.readline() == b'+OK\r\n'
        assert replies.readline() == b'$' + str(len(value)).encode() + b'\r\n'
        assert replies.readline() == value + b'\r\n'
        n += 1
        time.sleep(0.05)
    print(f'Mini-Redis verified {n} SET/GET pairs', flush=True)
PY
traffic=$!
pids+=("$traffic")
for attempt in {1..20}; do
    if timeout 5 target/release/examples/hello_world; then break; fi
    test "$attempt" -lt 20
    sleep 0.1
done
timeout 15 target/release/examples/sub >target/mixed-subscriber.log &
subscriber=$!
pids+=("$subscriber")
for attempt in {1..20}; do
    timeout 5 target/release/examples/pub
    if grep -q 'channel: foo; message = b"bar"' target/mixed-subscriber.log; then break; fi
    sleep 0.1
done
wait "$subscriber"
grep -q 'channel: foo; message = b"bar"' target/mixed-subscriber.log
RITSU_SOAK_SECONDS=$((seconds + 180)) RITSU_SOAK_BLOCK_WORKER=1 target/release/examples/soak &
files=$!
pids+=("$files")
RITSU_DEMO_SECONDS=$seconds RITSU_DEMO_RESTARTS=1 bash scripts/demo.sh 4 &
demo=$!
pids+=("$demo")
wait "$demo"
# Both background workloads must still be running after the demo's full phase.
kill -0 "$files" "$traffic"
wait "$files"
wait "$traffic"
kill -INT "$server"
wait "$server"
pids=()
