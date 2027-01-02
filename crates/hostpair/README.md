# hostpair

An unpublished Rust library and stdin command for one performance metric in one
predeclared workload and architecture. No runtime or third-party dependency.
See the [quality bar](../../docs/paired-screen.md). `judge(Plan, samples)` returns
an organization-independent verdict and one row per planned host.

```sh
# Five hosts, five rounds. A and repeat have the same executable identifier.
for h in 1 2 3 4 5; do
  for r in 1 2 3 4 5; do
    printf '%s\t%s\ta\tcontrol\t100\n' "$h" "$r"
    printf '%s\t%s\trepeat\tcontrol\t100\n' "$h" "$r"
    printf '%s\t%s\tb\tcandidate\t103\n' "$h" "$r"
  done
done | cargo +stable run --locked -q -p hostpair -- 5 5 lower 2 warn
```

Input is headerless UTF-8 TSV with integer host and round IDs (1-based), arm,
executable identifier (collector-supplied, no whitespace), and a positive finite
value or `!reason` with a single-token rejection reason. Blank lines are ignored;
missing samples are omitted. A round with any explicit rejection is counted as
rejected rather than missing, and rejection reasons count individual samples.
Use separate commands for mandatory comparisons against multiple controls.
`higher` compares reciprocal cost (a loss budget of 2% means throughput must be
at least `1 / 1.02` of control). Rotate arm order, predeclare the budget and host
roster, and report CPU/lag refusals from the collector. Reused VMs or fictitious
build IDs do not give independent evidence.

`allow` prints results without a lint diagnostic, `warn` adds a warning,
`deny` (default) exits 1 for loss and 2 for inconclusive; pass exits 0 and
invalid input always exits 3. A judge cannot recover evidence that was never
collected, nor certify that the caller actually used the same binary. The fixed
host vote threshold is designed for independent hosts under a fair-vote null;
correlated hosts, arm-order bias, and multiple metrics require separate controls.

Licensed under MIT or Apache-2.0 at your option.
