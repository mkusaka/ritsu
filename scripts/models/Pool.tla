------------------------------ MODULE Pool -------------------------------
EXTENDS Naturals
\* One cached connection, one checkout. No inference of silence from Pending:
\* one or many interrupted polls have the same unknown observation. An idle
\* check can only reject what it sees. A later response may race it.
VARIABLES
    \* @type: Str;
    phase,
    \* @type: Str;
    seen,
    \* @type: Int;
    attempts,
    \* @type: Bool;
    eof,
    \* @type: Bool;
    sent,
    \* @type: Bool;
    broken
vars == <<phase,seen,attempts,eof,sent,broken>>
Start(fault) == /\ phase = "Cached" /\ seen = "None" /\ attempts = 0
                /\ eof = FALSE /\ sent = FALSE /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Checkout == /\ phase = "Cached" /\ phase' = "Probe"
            /\ UNCHANGED <<seen,attempts,eof,sent,broken>>
Interrupt == /\ phase = "Probe" /\ seen' = "Unknown"
             /\ attempts' = IF attempts < 2 THEN attempts + 1 ELSE attempts
             /\ UNCHANGED <<phase,eof,sent,broken>>
Reject(kind) == /\ phase = "Probe" /\ phase' = "Discard" /\ seen' = kind
                /\ UNCHANGED <<attempts,eof,sent,broken>>
Stray == Reject("Data")
End == Reject("EOF")
Borrow == /\ phase = "Probe" /\ phase' = "Upload" /\ seen' = "Unknown"
          /\ UNCHANGED <<attempts,eof,sent,broken>>
HalfClose == /\ phase = "Upload" /\ eof' = TRUE
             /\ UNCHANGED <<phase,seen,attempts,sent,broken>>
\* 580800b8: peer EOF during a successful response stopped the request too.
Finish == /\ phase = "Upload" /\ phase' = "Returned" /\ sent' = ~(broken /\ eof)
          /\ UNCHANGED <<seen,attempts,eof,broken>>
Next == Checkout \/ Interrupt \/ Stray \/ End \/ Borrow \/ HalfClose \/ Finish
Safe == /\ (seen \in {"Data", "EOF"} => phase = "Discard")
        /\ (phase = "Returned" => sent) /\ attempts <= 2
\* No new upload after observed stray bytes. The peer can delay probes and
\* writes arbitrarily; progress needs a probe decision and writable output.
Spec == Init /\ [][Next]_vars /\ WF_vars(Stray \/ End \/ Borrow) /\ WF_vars(Finish)
Progress == /\ (phase = "Probe" ~> phase \in {"Discard", "Returned"})
            /\ (phase = "Upload" ~> sent)
=============================================================================
