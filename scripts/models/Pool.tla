------------------------------ MODULE Pool -------------------------------
EXTENDS Naturals
\* One cached connection, one checkout. The probe polls one read at most twice.
\* Pending without a wake is a waiting read, so the connection is reused. An
\* interrupted poll says nothing: poll again, and after a second interruption
\* discard the connection. A later response may still race the probe.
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
Interrupt == /\ phase = "Probe" /\ attempts = 0 /\ seen' = "Unknown"
             /\ attempts' = 1 /\ UNCHANGED <<phase,eof,sent,broken>>
Again == /\ phase = "Probe" /\ attempts = 1 /\ phase' = "Discard"
         /\ attempts' = 2 /\ UNCHANGED <<seen,eof,sent,broken>>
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
Next == Checkout \/ Interrupt \/ Again \/ Stray \/ End \/ Borrow \/ HalfClose \/ Finish
Safe == /\ (seen \in {"Data", "EOF"} => phase = "Discard")
        /\ (phase = "Returned" => sent) /\ attempts <= 2
        /\ (attempts = 2 => phase = "Discard")
\* No new upload after observed stray bytes. The peer can delay probes and
\* writes arbitrarily; progress needs a probe decision and writable output.
Spec == Init /\ [][Next]_vars /\ WF_vars(Stray \/ End \/ Borrow) /\ WF_vars(Finish)
Progress == /\ (phase = "Probe" ~> phase \in {"Discard", "Returned"})
            /\ (phase = "Upload" ~> sent)
=============================================================================
