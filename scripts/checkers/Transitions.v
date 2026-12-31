(* These decisions do not establish notification delivery or TLS I/O. *)
Require Import Primitives State.
Import Primitives.Primitives State.State.

Theorem residue_exact : forall stopped done pending,
  ports_has_residue stopped done pending =
    Ok (andb (negb stopped)
             (match done with None => false | Some finished => orb pending (negb finished) end)).
Proof. intros [] [[|]|] []; reflexivity. Qed.

Theorem handshake_exit_exact : forall handshaking tickets failed,
  tls_handshake_exit handshaking tickets failed =
    Ok (negb handshaking, andb (andb (negb handshaking) tickets) (negb failed)).
Proof. intros [] [] []; reflexivity. Qed.

Print Assumptions residue_exact.
Print Assumptions handshake_exit_exact.
