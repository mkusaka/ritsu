# Borrow the TLS sender waker in production

- Board ID: `tls-borrowed-waker`; latest stage: Rejected · decision 0601.
- Rounds: 2; latest result: 9.39–10.31% fewer RMWs; exact instruction and idle checks did not qualify.
- Next: Require matched idle and instruction wins without a new production dependency.

## Round 2, 2027-01-03

**Plan:** Borrow the observer instead of owning another waker; include setup, idle bytes and exact whole-window checks.

**Do:** [run 53298201368](https://github.com/mkusaka/ritsu/actions/runs/53298201368).

**Check:** 9.39–10.31% fewer RMWs but some instruction counts grew; idle heap inconclusive.

**Act:** [Decision 0601](../decisions.md#decisions) rejects the borrow and its production dependency.

## Round 1, 2027-01-02

**Plan:** Keep a reusable observer in the TLS sender; count established records but do not treat that result as setup evidence.

**Do:** [Fixed-window trials](../copy-lints.md#fixed-window-trials).

**Check:** 6.44–8.67% fewer RMWs on two architectures; one extra stored waker and no priced sender setup.

**Act:** [Decision 0571](../decisions.md#decisions) leaves the cut open.
