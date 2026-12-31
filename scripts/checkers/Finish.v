(* All previous half-close states and both incoming END_STREAM decisions.
   The caller's choice of stream and event is outside this transition. *)
Require Import Primitives State.
Import Primitives.Primitives State.State.

Theorem finish_exact : forall was local remote,
  rules_finish was local remote =
    Ok (mkrules_Ends_t (orb (rules_Ends_local was) local)
                       (orb (rules_Ends_remote was) remote)).
Proof. intros [l r] local remote. destruct l, r; reflexivity. Qed.

Print Assumptions finish_exact.
