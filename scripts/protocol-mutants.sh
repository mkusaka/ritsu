#!/usr/bin/env bash
# Run or list a round-robin shard with the same package and feature selection as CI.
set -euo pipefail
case "${1:-}" in
    ws)
        MUTATION_PACKAGES=ritsu-ws
        MUTATION_FEATURES=ritsu-ws/unstable-h2,ritsu-ws/test-clock
        tests=ritsu-ws
        ;;
    tls)
        MUTATION_PACKAGES=ritsu-tls
        MUTATION_FEATURES=ritsu-tls/http,ritsu-tls/test-clock,ritsu-tls/webpki-roots,ritsu-tls/platform-verifier
        tests=ritsu-tls
        ;;
    http)
        MUTATION_PACKAGES=ritsu-http,ritsu-http-proto
        MUTATION_FEATURES=ritsu-http/unstable-h2,ritsu-http/test-clock,ritsu-http-proto/unstable-h3,ritsu-ws/unstable-h2,ritsu-ws/test-clock
        tests=ritsu-http,ritsu-http-proto,ritsu-ws
        ;;
    *) echo 'Usage: protocol-mutants.sh {ws|tls|http} PART/PARTS [--list]' >&2; exit 2 ;;
esac
sources=()
for name in ${MUTATION_PACKAGES//,/ }; do sources+=("crates/$name/src"); done
export MUTATION_PACKAGES MUTATION_FEATURES MUTATION_SHARDING=round-robin
exec "$(dirname "$0")/mutate.sh" "${sources[*]}" "$tests" "${2:?Expected PART/PARTS}" "${3:-}"
