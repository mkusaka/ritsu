# Raise the supported Rust floor based on a matched compiler screen

- Board ID: `raise-rust-floor`; latest stage: Rejected.
- Rounds: 1; latest result: Rust 1.95 retained.
- Next: Require a portable operation or binary-size win before raising the floor.

## Round 1, 2027-01-02

**Plan:** Compare unchanged Ritsu on Rust 1.95.0 and 1.101.0 before trying newer syntax; price linked text and paired operation cost on both architectures.

**Do:** [Compiler-only matrix](../rust-version.md#compiler-only-rust-1950-to-11010).

**Check:** The compiler changed instruction counts; the report does not recommend changing the supported floor.

**Act:** Keep 1.95; evaluate proposed source edits independently against 1.101.0.
