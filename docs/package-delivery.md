# Delivering the six user crates

The archives work together, not yet as registry packages. All remain
`publish = false`. The owner must choose names, owners and whether to publish
the runtime helpers separately. The order below assumes the current split.
Recheck it after the [task core replacement](task-core-stage2.md).

## What the archive test establishes

Run `bash scripts/packages.sh` on Linux or macOS with stable Rust, Python 3.11+
and a warm Cargo cache (`cargo +stable fetch --locked` on a new checkout).
The check compares licenses and checks local README links inside each archive.
Links to the guide, other crates, CI and fuzzing use repository URLs rather
than paths out of the package. They follow main during development. Before
creating the release tag, run `python3 scripts/package-links.py v1.0.0` (use
the actual tag), review and commit the link changes, then tag that commit.
Run `python3 scripts/package-links.py --check v1.0.0` against the tagged tree
before packaging. The script preserves paths and fragments; it does not
verify that the tag exists or that the linked anchors resolve on GitHub.

[The reader](../scripts/consumer.py) extracts ten `cargo package` archives into
a temporary workspace. It uses Cargo's normalized manifests and patches the
registry with those directories. It seeds resolution with the workspace lock,
not checkout paths. The guide and a private replay manifest are separate inputs.
Rustdoc runs all 13 README and eight guide examples. [Loopback calls](../scripts/consumer.rs)
also exercise the functions that the snippets only define. The check builds and
runs all 23 example targets, including the private ones. It checks a single local
WebSocket case and short starts of workload tools, not conformance, endurance or speed.

The stable CI suite also checks a standalone consumer of all six extracted
user libraries with representative stable opt-ins. Its lock starts from the
repository lock; it must resolve the archives themselves and must not need
`ritsu-check`, `ritsu-core-proto` or `ritsu-http-replay`. No checkout paths
or publishing credentials are involved.

Ordinary offline packaging of `ritsu` stopped at `ritsu-macros`: Cargo needs it
even though the feature is optional. Archive preparation still omits archive
lock generation and uses the consumer checks in place of Cargo's package
verification. This dry run is not `cargo publish --dry-run` against crates.io:
it establishes neither unpatched installation nor fresh resolution.

## Proposed publication order

| Order | Crate | Delivery and promise |
| --- | --- | --- |
| 1 | `verus-async` | Publish or move its executable code into `ritsu`. The runtime calls its queue, wake and join transitions. Keep proof drivers private. Promise compatibility with the matching runtime, not verification of user code. |
| 1 | `verus-memory` | Publish or fold in its executable storage and admission code too. Keep model and proof tools private. Do not promise the `internals` re-exports as public storage APIs. |
| 1 | `ritsu-macros` | Publish before `ritsu` if keeping `macros`. Attribute macros need a separate proc-macro crate. Support the syntax re-exported by `ritsu`; keep its reverse test dependency local. |
| 1 | `ritsu-http-proto` | Publish the HTTP/1.1 wire types and parser without a runtime dependency. Keep experimental codecs out of the stable promise. Move tests needing `ritsu` or later siblings out of the release graph. |
| 2 | `ritsu` | Publish the runtime, I/O and cancellation contracts. Keep `internals` and test controls private. Do not drop the two executable helpers just because their names mention proofs. |
| 3 | `ritsu-http` | Publish HTTP/1.1 client and server on `ritsu` and `ritsu-http-proto`. Do not expose the replay driver. |
| 4 | `ritsu-ws` | Publish framing and streams on `ritsu` and the parser. The optional `http` feature needs the published HTTP crate. |
| 5 | `ritsu-tls` | Publish TLS streams on `ritsu`, with `http` for HTTPS clients. Preserve the public rustls type identity. Tests also use WebSocket. |
| 6 | `ritsu-compat` | Publish adapters last. Each of `hyper`, `tokio-io` and `futures-io` enables `ritsu`. The HTTPS example also uses TLS. No adapter requires the prototype in normal use. |

## Keep these checks in the repository

- `ritsu-core-proto` depends on `ritsu`, not the reverse. It includes sibling
  runtime sources. The compatibility crate names it only for development.
  The version on its runtime dependency allows the archive rehearsal; it does
  not make the prototype standalone. Keep `core_soak` and prototype tests in a
  private test package. Integrate the replacement rather than publishing both cores.
- `ritsu-http-replay` has no independent library source. Its manifest compiles
  the HTTP sources again with scripted peer support. The `requests` example
  now uses the real package with `unstable-h2`. Move the peer checks and the
  HTTP crate's versioned replay dev-dependency to private tooling.
  Keep the test-only schedule generator from `ritsu-check` there too.
- The runtime's `cfg(doctest)` includes `docs/guide.md` outside its archive.
  Keep running the separate guide check; move that include to a workspace test
  before release. Compatibility tests and `core_soak` reach into TLS fixtures
  and HTTP internals. Parser, HTTP, WebSocket and adapter tests read files from
  `fuzz/corpus`. Keep those tests in the checkout or package their fixtures.
  Benchmark, model, stress, demo and proof workspaces need no registry names.

Before release, add metadata and license copies to any helpers kept separate.
Remove private targets and their manifest entries together; retain the tests
in CI. Check the archive inventory again. After owner approval dry-run in order
with ordinary lock generation and verification, waiting for each dependency to
be available before its users. Finally install a new consumer using only registry
versions, without patches or the workspace lock, and repeat the examples.
