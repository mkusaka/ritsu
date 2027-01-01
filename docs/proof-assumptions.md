# Which proof contracts still need trust?

Two old scheduler contracts let Verus prove `false`. A lock model could
supply a second copy of an exclusive table, and a child wait gave out a
signal right before a poll. None of these four contracts remains in that
form. This is a change to proof scope, not evidence that a running driver
wrapped a counter or duplicated a child.

For unchecked internal producer contracts, including premises that are not
Verus declarations, see the [observation inventory](observation-assumptions.md).

## Inventory and evidence

Audit base `721df86a`: 50 distinct declarations. Count `some_rings` once
(it carried both `external_body` and `axiom`). Four were **false** (F),
seven **no longer needed** (N). Three F and all seven N were removed;
`Ready::next` was repaired in place. The remaining 40 comprise 19 external
bodies, 20 specifications and one axiom (38 T, two U). No Verus `admit` or `assume` call.

**T** means **true and tested** within the stated domain. **U** means
**true and untested**: review supports it, not an executable test of the
fact itself. Each code in a grouped row applies to every listed name.
For an opaque type, T refers to the operations on the real type, not layout
or the verifier's encoding. Tests sample executions; none establishes a
universal law. All result contracts below concern normal return. Allocation
failure, unwinding, leaks and progress are not successful results.

Source references are relative to `library` in Rust [1.101.0](https://github.com/rust-lang/rust/tree/4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25/library)
(runtime, including its rustdoc) and [1.100.1](https://github.com/rust-lang/rust/tree/20ddd01716a87c0fcf06ae4752d85a4abc15bcdf/library)
(Verus toolchain). The [pinned vstd](https://github.com/verus-lang/verus/tree/fb5279106582f89d3b3124a4650f55c31780443c/source/vstd)
models unchecked UTF-8, HashMap entries, integer rotations, byte case
conversion and `try_reserve_exact`; those are not the checked, BTreeMap,
deque, string and infallible-signature operations below.

### Repaired and removed

| Base declaration | Class | Counterexample or replacement and evidence |
| --- | --- | --- |
| [watch](../crates/ritsu-core-proto/proofs/watch.rs) `add_one` | F → removed | `core/src/sync/atomic.rs` says `fetch_add` wraps. Starting at `usize::MAX` cannot give the mathematical successor in a `usize`. The old precondition required only the right atomic ID. `charge` now uses vstd `fetch_add_wrapping` with a linear free credit. `free.len() + used <= usize::MAX` excludes overflow; `release` consumes the matching debt and returns one credit. `one_place` spends the last one twice with a refund between. The driver must still supply distinct credits for concurrent and provisional registrations. |
| `watch::clear_in_lock` | F → removed | Supply worker 0 and a ghost map with `0 → 1`. A bitwise AND cannot establish that the map contains zero. `withdraw` uses `fetch_and` and checks `Taken(0)` before `Withdraw`. The first step records the locked observation, not an inference from the mask. `grew` constructs a spare offer. [Source checks](../scripts/duty-proof.py) pin `Locked::has_offer` to the actual zero movable count, worker and mutable queue, and pin the native word operations. See `spare_work_and_a_worker_that_falls_asleep_see_each_other`. |
| [readiness](../crates/ritsu-core-proto/proofs/readiness.rs) `Mutex::lock` | F → removed | A poisoned std lock returns `Err`; a second lock by its holder need not return. The old stub always supplied `Ok` with linear views and a credit from only `&self`. The verified model now acquires a vstd `rwlock::WriteHandle`, obtains one credit in exec mode and must return the settled rows and matching views through that handle. [Source check](../scripts/readiness-proof.py) ties release to `mem::drop`. This models successful acquisitions only, not std poisoning or progress. `a_forgotten_waiter_that_fails_does_not_poison_the_lock` and `readiness_check` exercise production. |
| `readiness` opaque `Mutex`, `Mutex::new`, `Mutex::default`, `AtomicU32::new` | N | `start` creates both atomic permissions and verifies the initial lock predicate with `RwLock::new`. Only Rust signatures outside verified code remain for the two unchecked `Default` dependencies. No assumption that an arbitrary default supplies these resources. |
| [task_rights](../crates/ritsu-core-proto/proofs/task_rights.rs) `some_rings` | N | The invariant carries the chosen predicate. `handle_cells` constructs it as `w is Some` for the handle, exactly the policy required by `wait` and `end`. `None` is not callable. `no_waker_stays_behind_after_the_end` and `histories_agree_with_the_model` cover the receiver. |
| [children](../crates/ritsu/proofs/children.rs) opaque `Ready`, `Next` | N | Ordinary verified structs record the owner and the outstanding mutable hand borrow. No opaque integer stand-ins. |
| `children` `Ready::next` | F → T | [Construction](../crates/ritsu/src/runtime/ready.rs) only stores a reference and `registered = false`. An empty queue and a dropped wait cannot supply a key. The hand stays borrowed; only `awaited()` supplies a matching right, otherwise the hand is empty. `vstd/future.rs` relates the direct await to its output. `abandoned_join_removes_parent_then_abort_retains_key` and `budget_yield_does_not_remove_a_key_before_poll` cover cancellation. No claim about arbitrary manual repoll. |

### Shared standard library declarations (21)

All are in [std_specs.rs](../crates/verus-memory/proofs/support/std_specs.rs).
Tests below are in [checked_utf8](../crates/verus-memory/tests/checked_utf8.rs)
and [std_specs](../crates/verus-memory/tests/std_specs.rs).

| Names | Class | Documentation, implementation and boundary case |
| --- | --- | --- |
| `ExUtf8Error`, `str::from_utf8`, `Utf8Error::valid_up_to`, `Utf8Error::error_len` | T | `core/src/str/{converts,validations,error}.rs`: conversion borrows the original bytes. The validator records the start of the first bad scalar and distinguishes missing continuation from an illegal byte. Compare `vstd/utf8.rs` `valid_first_scalar` and `valid_utf8`. `checked_utf8` checks all lengths through two in debug; `truncation_after_a_long_prefix_is_not_a_broken_scalar` crosses aligned ASCII blocks, surrogate and U+10FFFF boundaries. No assumption about a present error's numeric length. |
| `ExDrain`, `VecDeque::drain`, `ExVecDrain`, `Vec::drain` | T | `alloc/src/{collections/vec_deque,vec}/{mod,drain}.rs`: in-bounds ordered range per `std_specs/range.rs`; cursor advances through the range, drop closes the gap. Deque `remaining` decreases even across the wrap. `drain_extend_and_unlock` and `partial_drains_repair_both_ends_even_for_zero_sized_items` test empty, partial, reverse and zero-sized cases. Forgetting a drain may leak unrelated elements; the proof clients must consume or drop it. |
| `Extend::extend` for `Vec` and `VecDeque` | T | Both `mod.rs` implementations feed `into_iter()` to `SpecExtend` in order. The sequence equation needs the vstd prophetic iterator laws, not a size hint or a second iteration. The two drain tests move into nonempty destinations. No guarantee after a panicking iterator. |
| `ExOccupied`, `BTreeMap::first_entry`, `OccupiedEntry::get`, `OccupiedEntry::remove_entry` | T | `alloc/src/collections/btree/{map,map/entry}.rs`: first leaf's right binding or none, reborrow the value, remove the same pair. Requires a well-formed map and lawful order, no mutation of key ordering. `least_binding_is_kept_or_removed` checks empty, replacement, leave and removal against an independent table. |
| `entry_kept` | U | A resolved unused entry retains its binding, following vstd `std_specs/hash.rs` `axiom_has_resolved_occupied_entry`. No mutable entry operation other than consuming removal is specified. The preceding test checks the Rust behavior, not `has_resolved` or the removal prophecy. Revisit before exposing value mutation. |
| `ExMutex`, `ExGuard`, `ExPoison`, `Mutex::lock`, `MutexGuard::{deref,deref_mut}` | T | `std/src/sync/poison/mutex.rs`: `MutexGuard::new` maps the poison result, both dereferences address `lock.data`, guard drop unlocks. Only `Ok` entails the client invariant; initialize and restore it at every release. `drain_extend_and_unlock` checks exclusion and reacquisition; `a_poisoned_guard_is_not_a_successful_lock` checks recovery and clearing poison. No recursive acquisition guarantee. |

### Other retained declarations (18, plus the repaired wait above)

| Names | Class | Evidence and limits |
| --- | --- | --- |
| `children` `Arena::{is_empty,get_mut,insert,remove}` | T | [arena_layout.rs](../crates/verus-memory/src/arena_layout.rs) tests count, checks arena/index/generation, allocates and retires cells. Fresh key only on success. `arena_mutation_preserves_every_other_key_across_sparse_reuse`, `arena_values_skip_holes_and_follow_reused_slots` and [check-arena.py](../crates/verus-memory/check-arena.py) exercise sparse reuse. The proof adapter still transfers the matching authority fragment. |
| `children` `Ready::{push,take}`, `Next::poll` | T | `runtime/ready.rs` publishes and detaches under the same lock, wakes after unlock, pops once or registers, and discards the displaced waiter after selection. `abort_all_and_shutdown_deliver_each_member_once` and `finish_during_a_budget_split_scan_keeps_the_exact_generation` exercise these transfers. This is not a proof that a pending child eventually signals. |
| `readiness` `core::mem::drop` | U | `core/src/mem/mod.rs` consumes its argument; no postcondition, destructor receipt or panic guarantee. Still needed for displaced waiters, **not** the exclusive release model. |
| `support/requests` `ExWaker`, `task/requests` `request` | T | `core/src/task/wake.rs` consumes via `ManuallyDrop` and calls `vtable.wake(data)` once. The log counts direct requests, not polls, recursive wakes or distinct tasks. `equal_targets_still_receive_one_call_per_timer` and `hostile_wakers_stop_neither_the_owner_nor_other_timers`; [limits](tcb.md#waker-identity-is-not-a-call-receipt). |
| `frame/mask` `append_blocks` | T | `core/src/slice/mod.rs` `as_chunks::<16>` leaves no tail for multiples of 16; `core/src/iter/adapters/flatten.rs` and vector extension preserve block order. `append_matches_in_place` covers zero, all phases and existing prefixes. [Iterator boundary](tcb.md#websocket-mask-append). |
| `shared/connect` `ExAddress`, `SocketAddr::is_ipv6` | T | `core/src/net/socket_addr.rs` matches `V6`, not an address range or port. `stable_starts_and_original_last_error` covers repeated addresses and both families. |
| `redirects` `String::with_capacity`, `str::to_ascii_lowercase` | T | `alloc/src/{string,str}.rs`: empty Vec on construction; fold ASCII bytes only. Non-ASCII, embedded zero and empty prefix in the UTF-8 test above; `redirects_and_pool_keys_agree` checks the adapter. No capacity or allocation promise. |
| `h2_frame` and `h2_streams` `Vec::reserve_exact` (two declarations) | T | `alloc/src/vec/mod.rs` reserves via the buffer without changing length or elements. Byte-sized totals through `isize::MAX`; streams also allow totals through 65,536. Not a guarantee that a huge element allocation succeeds. `full_padding_survives_payload_reservation_and_split`, `cancel_during_trailers_releases_padded_data_once` and `reservation_and_wrapped_rotation_preserve_the_sequence`. |
| `support/h2_routes` `VecDeque::rotate_left` | T | `alloc/src/collections/vec_deque/mod.rs` checks the cut and rotates by it or the complementary distance. The reservation test covers empty and every cut of a wrapped deque; `hundred_ready_replies` exercises the driver. |

## Independent bounded checks

[Kani coverage](checkers.md#kani-coverage-and-limits) tracks checks of the
native adapters in this ledger. In particular, checked UTF-8, drain and
extend, reserve and rotate, first entry and guard access are observable on
concrete Rust types. The guards are neither contended nor poisoned; the
models' prophecy and linear rights are not runtime values. The arena check
exercises native generations; the ready and request checks observe one
queue and the immediate notifications only. `drop` still has no general
postcondition; testing one in-place destruction does not give that contract
a receipt for arbitrary T.

## Coverage, vacuity and remaining premises

- Scan Rust below `crates/*/src`, `crates/*/proofs` and all `crates/verus-*`
  for `external_body`, `assume_specification`, `axiom`, `assume` and `admit`.
  Exclude comments and ordinary identifiers: `admit` is admission logic,
  including `stealing`, `file_cas` and `worker_credits`. Calls to vstd's
  trailing-zero and BTreeMap length lemmas are imported library facts, not
  local declarations. Zero inputs have the word width in trailing zeros;
  the duty caller tests nonzero before indexing.
- Count source declarations, not macro expansion. The pinned
  [attribute rewriter](https://github.com/verus-lang/verus/blob/fb5279106582f89d3b3124a4650f55c31780443c/source/builtin_macros/src/attr_rewrite.rs#L1286)
  deliberately generates an `external_body` with **`requires false`** for
  the unverified signature of a `with` function. This is a call barrier,
  not a proof: the checked sibling receives the ghost arguments and the
  real body. Omitting `proof_with!` cannot give a verified caller a free
  postcondition. [Syntax expansion](https://github.com/verus-lang/verus/blob/fb5279106582f89d3b3124a4650f55c31780443c/source/builtin_macros/src/syntax.rs#L1721)
  also marks uninterpreted symbols external. The 57 source `uninterp spec fn`
  declarations define no facts by themselves. `--no-cheating` consequently
  rejects even `task_rights` (the `has_output` symbol and generated stubs).
  Trust in those rewrites is U; normal verification and negative controls
  check the annotated bodies, not the macro implementation.
- Following `scripts/proof_inputs.py` `reached` from direct proof, temporal
  and iRC11 roots gives 14 potential readers of the shared specs, four of
  the wake wrapper and three of the mask. Within the 14, ten mention drain,
  eight extend and six checked UTF-8. These are conservative source counts,
  not solver dependency counts. Hence the extra short executable tests of
  partial drains and long prefixes.
- A lexical screen for literal false, self-inequality, strict self-order and
  a premise plus its negation found no direct contradiction. Nonempty
  examples include empty ranges, minimum map keys, zero-length reservations,
  `start`, `one_place`, `grew` and `handle_cells`. The old `add_one` at MAX
  and `clear_in_lock` on the singleton above each verified `assert(false)`;
  the vstd operations reject both. Separate probes immediately after
  `next.await` and `is_live` also reject `assert(false)`. These checks and
  the wrong-rule controls do not decide satisfiability of arbitrary predicates.
- At the audited revision, the [coverage ledger](proof-gaps.txt) had 150
  gaps, **not** 150 logical premises.
  The 110 `direct` rows cover the core (52), runtime (21), test and stress
  infrastructure (10), demo (11), HTTP (7) and TLS (9). A source check or a
  model does not verify a native atomic, lock or callback. In particular
  `room::change` retries with the observed value even when it equals the
  candidate. Keep both `poll` and both `drop` occurrences where listed.
  The remaining rows record 16 `no-proof`, 15 `no-production`, six
  `model-only` and three `no-source` relationships. None of these edits
  changes a relationship. Recheck with `python3 scripts/proof-coverage.py --check`.
- For the [path ledger](tcb.md), T applies to the adapter behaviors exercised
  by the named tests there, not to a stronger universal claim. U applies
  to the remaining conditional premises: compiler, allocation, pin and
  destruction semantics, verifier soundness, lawful external implementations,
  faithful driver/identity and history projections, OS and clock contracts,
  lock progress, terminating callbacks and eventual service. The source of
  each premise and the scope of its tests are given by path there. These
  are conditions on an application or platform, not unconditional theorems
  about all Rust programs. In particular a poisoned lock, leaked cursor,
  hostile callback or indefinitely pending future can violate those conditions.
- Do not use the experimental [weak wrapper](https://github.com/verus-lang/verus/blob/d2b273e8d5831a607c144597d57e885f8050d34a/source/vstd/atomic_weak.rs#L886)
  to identify the failed CAS load. It passes the expected operand to
  `update_fail`, not `Err(v)`. The local failure-history premises in
  `retry`, `queue`, `file_gate`, `file_cas` and `file_reply` use the actual
  observation; `attempt` does not infer its failure payload's message from
  the wrapper. In contrast vstd `atomic.rs` allows equal-value weak failure
  and preserves the permission. `a_full_word_wraps_and_a_failed_exchange_reports_the_observation`
  tests mismatch and permits both outcomes on equality; it cannot force a
  spurious failure. No SC result here validates a weak-memory history.
