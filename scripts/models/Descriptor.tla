---------------------------- MODULE Descriptor ----------------------------
EXTENDS Naturals
\* Two one-worker runtimes, one descriptor. A copied event owns its queue
\* identity even if B allocates the same numeric key. A keeps its registration
\* until extraction/drop; only B can notify the successor waiter.
VARIABLES
    \* @type: Str;
    place,
    \* @type: Bool;
    saved,
    \* @type: Bool;
    waiting,
    \* @type: Str;
    edge,
    \* @type: Int;
    calls,
    \* @type: Bool;
    broken
vars == <<place,saved,waiting,edge,calls,broken>>
Start(fault) == /\ place = "A" /\ saved = FALSE /\ waiting = FALSE /\ edge = "None"
                /\ calls = 0 /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Capture == /\ place = "A" /\ ~saved /\ saved' = TRUE
           /\ UNCHANGED <<place,waiting,edge,calls,broken>>
Close == /\ place = "A" /\ place' = "Closed" /\ UNCHANGED <<saved,waiting,edge,calls,broken>>
Move == /\ place = "Closed" /\ place' = "B" /\ UNCHANGED <<saved,waiting,edge,calls,broken>>
Subscribe == /\ place = "B" /\ ~waiting /\ calls = 0 /\ waiting' = TRUE
             /\ UNCHANGED <<place,saved,edge,calls,broken>>
ReadyB == /\ place = "B" /\ edge = "None" /\ edge' = "Ready"
          /\ UNCHANGED <<place,saved,waiting,calls,broken>>
DeliverB == /\ place = "B" /\ waiting /\ edge = "Ready"
            /\ waiting' = FALSE /\ edge' = "Sent" /\ calls' = calls + 1
            /\ UNCHANGED <<place,saved,broken>>
\* The control mistakes a delayed A event for one from B.
LateA == /\ saved /\ saved' = FALSE
         /\ LET wrong == broken /\ place = "B" /\ waiting IN
              /\ calls' = IF wrong THEN calls + 1 ELSE calls
              /\ waiting' = (waiting /\ ~wrong)
         /\ UNCHANGED <<place,edge,broken>>
Return == /\ place = "B" /\ place' = "Returned" /\ waiting' = FALSE
          /\ UNCHANGED <<saved,edge,calls,broken>>
Next == Capture \/ Close \/ Move \/ Subscribe \/ ReadyB \/ DeliverB \/ LateA \/ Return
Safe == /\ calls \in 0..1 /\ (calls = 1 <=> edge = "Sent")
        /\ (waiting => place = "B" /\ calls = 0)
Spec == Init /\ [][Next]_vars /\ WF_vars(DeliverB)
\* A call is also evidence of a subscription; a wrong call does not pay B's debt.
Progress == (place = "B" /\ (waiting \/ calls = 1) /\ edge = "Ready")
            ~> (edge = "Sent" \/ place = "Returned")
=============================================================================
