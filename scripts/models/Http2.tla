----------------------------- MODULE Http2 -------------------------------
EXTENDS Naturals
\* One request ID. Unit DATA; two independent receive windows. Controls
\* occupy one reply slot each; full input is backpressured or ends the run.
VARIABLES
    \* @type: Str;
    stream,
    \* @type: Str;
    phase,
    \* @type: Int;
    conn,
    \* @type: Int;
    credit,
    \* @type: Int;
    buffered,
    \* @type: Int;
    refund,
    \* @type: Int;
    replies,
    \* @type: Int;
    owed,
    \* @type: Int;
    away,
    \* @type: Int;
    pings,
    \* @type: Int;
    settings,
    \* @type: Bool;
    broken
Limit == 2
vars == <<stream,phase,conn,credit,buffered,refund,replies,owed,away,pings,settings,broken>>
Start(fault) == /\ stream = "New" /\ phase = "Open" /\ conn = Limit /\ credit = Limit
                /\ buffered = 0 /\ refund = 0 /\ replies = 0 /\ owed = 0
                /\ away = 0 /\ pings = 0 /\ settings = 0 /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Input == phase = "Open" /\ replies < Limit
Open == /\ Input /\ stream = "New" /\ stream' = "Live"
        /\ UNCHANGED <<phase,conn,credit,buffered,refund,replies,owed,away,broken>>
Data == /\ Input /\ stream = "Live" /\ conn > 0 /\ credit > 0
        /\ conn' = conn - 1 /\ credit' = credit - 1 /\ buffered' = buffered + 1
        /\ UNCHANGED <<phase,stream,refund,replies,owed,away,broken>>
Consume == /\ buffered > 0 /\ credit' = credit + 1 /\ conn' = conn + 1 /\ buffered' = buffered - 1
           /\ UNCHANGED <<phase,stream,refund,replies,owed,away,broken>>
Reset == /\ stream = "Live" /\ stream' = "Reset" /\ refund' = refund + buffered /\ buffered' = 0
         /\ UNCHANGED <<phase,conn,credit,replies,owed,away,broken>>
LateData == /\ Input /\ stream = "Reset" /\ conn > 0 /\ conn' = conn - 1 /\ refund' = refund + 1
            /\ UNCHANGED <<phase,stream,credit,buffered,replies,owed,away,broken>>
Grant == /\ refund > 0 /\ conn' = conn + refund /\ refund' = 0
         /\ UNCHANGED <<phase,stream,credit,buffered,replies,owed,away,broken>>
\* PING and SETTINGS share the control queue. ACKs never incur another ACK.
Control == /\ Input /\ replies' = replies + 1 /\ owed' = owed + 1
           /\ UNCHANGED <<phase,stream,conn,credit,buffered,refund,away,broken>>
\* Independent two-token bursts. Time may replenish both, not every turn.
Ping == /\ pings < Limit /\ Control /\ pings' = pings + 1 /\ UNCHANGED settings
Settings == /\ settings < Limit /\ Control /\ settings' = settings + 1 /\ UNCHANGED pings
Refill == /\ phase = "Open" /\ pings' = 0 /\ settings' = 0
          /\ UNCHANGED <<stream,phase,conn,credit,buffered,refund,replies,owed,away,broken>>
Ack == /\ Input /\ UNCHANGED vars
Write == /\ replies > 0 /\ replies' = replies - 1 /\ owed' = owed - 1
         /\ UNCHANGED <<phase,stream,conn,credit,buffered,refund,away,broken>>
\* Local GOAWAY after early refusal, not graceful shutdown. Cut off admission.
Refuse == /\ phase = "Open" /\ phase' = "Drain" /\ away' = away + 1
          /\ UNCHANGED <<stream,conn,credit,buffered,refund,replies,owed,broken>>
\* 4e0658e5: only a grace timer used to enable close, leaving an idle wait.
Finish == /\ phase = "Drain" /\ replies = 0 /\ stream # "Live" /\ refund = 0
          /\ phase' = IF broken THEN "IdleWait" ELSE "Closed"
          /\ UNCHANGED <<stream,conn,credit,buffered,refund,replies,owed,away,broken>>
FloodPing == Input /\ pings = Limit /\ Refuse
FloodSettings == Input /\ settings = Limit /\ Refuse
Next == \/ Ping \/ Settings \/ Refill \/ Ack
        \/ /\ Open \/ Data \/ Consume \/ Reset \/ LateData \/ Grant \/ Write \/ Refuse \/ Finish \/ FloodPing \/ FloodSettings
           /\ UNCHANGED <<pings,settings>>
Safe == /\ conn + buffered + refund = Limit /\ conn >= 0 /\ credit >= 0
        /\ (stream = "Live" => credit + buffered = Limit)
        /\ (stream = "Reset" => buffered = 0) /\ replies \in 0..Limit
        /\ owed = replies /\ away <= 1 /\ pings <= Limit /\ settings <= Limit
        /\ (phase = "IdleWait" => stream = "Live" \/ owed > 0 \/ refund > 0)
\* After refusal outstanding streams end or hit their limit. Output and
\* credit turns may be delayed without bound, but eventually get service.
Spec == Init /\ [][Next]_vars /\ WF_vars(Write /\ UNCHANGED <<pings,settings>>)
        /\ WF_vars(Grant /\ UNCHANGED <<pings,settings>>)
        /\ WF_vars(phase = "Drain" /\ Reset /\ UNCHANGED <<pings,settings>>)
        /\ WF_vars(Finish /\ UNCHANGED <<pings,settings>>)
Progress == /\ (phase = "Drain" ~> phase = "Closed")
            /\ (refund > 0 ~> refund = 0) /\ (replies = Limit ~> replies < Limit)
=============================================================================
