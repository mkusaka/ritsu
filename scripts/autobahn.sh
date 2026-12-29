#!/usr/bin/env bash
# Run the Autobahn WebSocket test suite against the ritsu-ws echo server and
# client. Requires a running Docker daemon and pulls an image. Reports are
# written to target/autobahn. Open index.html in either directory for details.
set -euo pipefail
cd "$(dirname "$0")/.."
# Docker Hub: https://hub.docker.com/v2/repositories/crossbario/autobahn-testsuite/tags/25.10.1
image=${AUTOBAHN_IMAGE:-crossbario/autobahn-testsuite@sha256:519915fb568b04c9383f70a1c405ae3ff44ab9e35835b085239c258b6fac3074}
server_port=${AUTOBAHN_SERVER_PORT:-9001}
fuzzer_port=${AUTOBAHN_FUZZER_PORT:-9002}
out=$PWD/target/autobahn
name=ritsu-autobahn-$$

docker info >/dev/null 2>&1 || { echo 'The Docker daemon is not running' >&2; exit 2; }
rm -rf "$out"
mkdir -p "$out"
cargo +stable build --release --locked -p ritsu-ws --example echo_server --example autobahn_client

# Docker Desktop runs containers in a VM, which reaches the host by name.
if [[ $(uname -s) == Darwin ]]; then
    host=host.docker.internal
    network=()
else
    host=127.0.0.1
    network=(--network host)
fi

echo_pid=
finish() {
    [[ -z $echo_pid ]] || kill "$echo_pid" 2>/dev/null || true
    docker rm -f "$name" >/dev/null 2>&1 || true
}
trap finish EXIT

# Wait up to 30 seconds for a listener.
wait_for() {
    for _ in $(seq 150); do
        if (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; then return; fi
        sleep 0.2
    done
    echo "Nothing listens on port $1" >&2
    return 1
}

# Groups 12 and 13 test compression, which ritsu-ws does not implement.
cat > "$out/fuzzingclient.json" <<JSON
{
  "outdir": "/autobahn/server",
  "servers": [{"agent": "ritsu-ws", "url": "ws://$host:$server_port"}],
  "cases": ["*"],
  "exclude-cases": ["12.*", "13.*"],
  "exclude-agent-cases": {}
}
JSON
cat > "$out/fuzzingserver.json" <<JSON
{
  "url": "ws://0.0.0.0:$fuzzer_port",
  "outdir": "/autobahn/client",
  "cases": ["*"],
  "exclude-cases": ["12.*", "13.*"],
  "exclude-agent-cases": {}
}
JSON

echo 'Testing the server'
target/release/examples/echo_server "127.0.0.1:$server_port" >"$out/server.log" 2>&1 &
echo_pid=$!
wait_for "$server_port"
# The network array is empty on macOS, which old bash treats as unset.
docker run --rm --name "$name" ${network[@]+"${network[@]}"} -v "$out:/autobahn" "$image" \
    wstest -m fuzzingclient -s /autobahn/fuzzingclient.json
kill "$echo_pid"
echo_pid=

echo 'Testing the client'
docker run -d --name "$name" -p "127.0.0.1:$fuzzer_port:$fuzzer_port" -v "$out:/autobahn" "$image" \
    wstest -m fuzzingserver -s /autobahn/fuzzingserver.json >/dev/null
# Docker's port proxy accepts before the server does, so retry the first call.
ran=
for _ in $(seq 30); do
    if target/release/examples/autobahn_client "127.0.0.1:$fuzzer_port" >"$out/client.log" 2>&1; then
        ran=1
        break
    fi
    sleep 1
done
if [[ -z $ran ]]; then
    cat "$out/client.log" >&2
    docker logs "$name" >&2 || true
    exit 1
fi

python3 scripts/autobahn-report.py "$out/server/index.json" "$out/client/index.json"
