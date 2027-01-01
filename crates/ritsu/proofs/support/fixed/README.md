# Fixed-core proof inputs

These are retained source inputs from `04394199`, not a second public
implementation. `driver-token.py` and `vacancy-proof.py` read the fixed
executor, `check-arena.py` uses the fixed JoinSet receipt, and
`observer-cuts.py` checks the fixed borrowed event. Their existing mutation
controls still run. Shared dependencies are still read from the live tree.

These checks do not establish the same properties for the moving-core
adapters. Review their public successors before removing the inputs.
