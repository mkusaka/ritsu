------------------------------ MODULE Http2 -------------------------------
EXTENDS Naturals
\* One data-bearing stream and one sibling fill the stream limit. The receive window
\* and the control queue hold two, each rate class one token, a turn three frames.
Limit == 2
Burst == 1
Batch == 3
VARIABLES
    \* @type: Str;
    stream,
    \* @type: Bool;
    sibling,
    \* @type: Str;
    phase,
    \* @type: Bool;
    acked,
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
    away,
    \* @type: Int;
    pings,
    \* @type: Int;
    settings,
    \* @type: Int;
    resets,
    \* @type: Int;
    tiny,
    \* @type: Int;
    local,
    \* @type: Int;
    work,
    \* @type: Bool;
    blocked,
    \* @type: Bool;
    broken
\* @type: () => <<Int, Int, Int, Int>>;
flow == <<conn,credit,buffered,refund>>
\* @type: () => <<Str, Bool>>;
streams == <<stream,sibling>>
\* @type: () => <<Int, Int, Int, Int, Int>>;
rates == <<pings,settings,resets,tiny,local>>
\* @type: () => <<Str, Int>>;
exit == <<phase,away>>
\* @type: () => <<Bool, Bool, Bool>>;
peer == <<acked,blocked,broken>>
vars == <<streams,flow,replies,rates,exit,peer,work>>
Start(fault) == /\ stream = "New" /\ sibling = FALSE /\ phase = "Open" /\ acked = FALSE
                /\ conn = Limit /\ credit = Limit /\ buffered = 0 /\ refund = 0 /\ replies = 0 /\ away = 0
                /\ pings = 0 /\ settings = 0 /\ resets = 0 /\ tiny = 0 /\ local = 0 /\ work = 0
                /\ blocked = FALSE /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Up == phase \in {"Open","Drain"}
\* Reading goes on after GOAWAY. A full queue ends it, see FloodQueue.
Input == Up /\ replies < Limit /\ work < Batch /\ work' = work + 1
\* A turn writes what it queued, as far as the socket takes it, before the next input.
Turn == /\ Up /\ work > 0 /\ (replies = 0 \/ blocked) /\ work' = 0
        /\ UNCHANGED <<streams,flow,replies,rates,exit,peer>>
Open == /\ Input /\ phase = "Open" /\ stream = "New" /\ stream' = "Live"
        /\ UNCHANGED <<sibling,flow,replies,rates,exit,peer>>
Second == /\ Input /\ phase = "Open" /\ stream = "Live" /\ ~sibling /\ sibling' = TRUE
          /\ UNCHANGED <<stream,flow,replies,rates,exit,peer>>
Data == /\ Input /\ stream = "Live" /\ conn > 0 /\ credit > 0
        /\ conn' = conn - 1 /\ credit' = credit - 1 /\ buffered' = buffered + 1
        /\ UNCHANGED <<streams,refund,replies,rates,exit,peer>>
Consume == /\ Up /\ buffered > 0 /\ credit' = credit + 1 /\ conn' = conn + 1 /\ buffered' = buffered - 1
           /\ UNCHANGED <<streams,refund,replies,rates,exit,peer,work>>
\* Unread bytes go back to the connection only. Nobody looks at the credit of a dead stream.
Retire == /\ stream' = "Reset" /\ refund' = refund + buffered /\ buffered' = 0 /\ credit' = Limit
          /\ UNCHANGED conn
Reset == /\ Input /\ stream # "New" /\ resets < Burst /\ resets' = resets + 1
         /\ Retire /\ UNCHANGED <<sibling,replies,pings,settings,tiny,local,exit,peer>>
LateData == /\ Input /\ stream = "Reset" /\ conn > 0 /\ tiny < Burst /\ tiny' = tiny + 1
            /\ conn' = conn - 1 /\ refund' = refund + 1
            /\ UNCHANGED <<streams,credit,buffered,replies,pings,settings,resets,local,exit,peer>>
Grant == /\ Up /\ refund > 0 /\ conn' = conn + refund /\ refund' = 0
         /\ UNCHANGED <<streams,credit,buffered,replies,rates,exit,peer,work>>
Empty == /\ Input /\ stream = "Live" /\ tiny < Burst /\ tiny' = tiny + 1
         /\ UNCHANGED <<streams,flow,replies,pings,settings,resets,local,exit,peer>>
Ping == /\ Input /\ pings < Burst /\ pings' = pings + 1 /\ replies' = replies + 1
        /\ UNCHANGED <<streams,flow,settings,resets,tiny,local,exit,peer>>
Pong == /\ Input /\ pings < Burst /\ pings' = pings + 1
        /\ UNCHANGED <<streams,flow,replies,settings,resets,tiny,local,exit,peer>>
Settings == /\ Input /\ settings < Burst /\ settings' = settings + 1 /\ replies' = replies + 1
            /\ UNCHANGED <<streams,flow,pings,resets,tiny,local,exit,peer>>
Ack == /\ Input /\ settings < Burst /\ settings' = settings + 1 /\ acked' = TRUE
       /\ UNCHANGED <<streams,flow,replies,pings,resets,tiny,local,exit,blocked,broken>>
Refill == /\ Up /\ pings + settings + resets + tiny + local > 0
          /\ pings' = 0 /\ settings' = 0 /\ resets' = 0 /\ tiny' = 0 /\ local' = 0
          /\ UNCHANGED <<streams,flow,replies,exit,peer,work>>
Write == /\ Up /\ ~blocked /\ replies > 0 /\ replies' = replies - 1
         /\ UNCHANGED <<streams,flow,rates,exit,peer,work>>
Block == /\ Up /\ ~blocked /\ blocked' = TRUE
         /\ UNCHANGED <<streams,flow,replies,rates,exit,acked,broken,work>>
\* A refused stream costs a queued RST_STREAM. Before the peer knows our limits it is
\* no fault of the peer, so the connection stops with GOAWAY as well.
Reject == /\ Input /\ phase = "Open" /\ local < Burst /\ local' = local + 1 /\ replies' = replies + 1
          /\ UNCHANGED <<streams,flow,pings,settings,resets,tiny,peer>>
Stop == phase' = "Drain" /\ away' = away + 1
Refuse == ~acked /\ Reject /\ Stop
Overflow == acked /\ stream = "Live" /\ sibling /\ Reject /\ UNCHANGED exit
Shutdown == phase = "Open" /\ Stop /\ UNCHANGED <<streams,flow,replies,rates,peer,work>>
\* An error ends the connection at once. Whatever was owed is dropped with it.
Fail == /\ phase' = "Closed" /\ replies' = 0 /\ sibling' = FALSE /\ stream' = "Reset"
        /\ conn' = Limit /\ credit' = Limit /\ buffered' = 0 /\ refund' = 0
        /\ UNCHANGED <<rates,away,peer>>
\* A peer that reads nothing cannot be assumed to drain replies.
Expire == Up /\ blocked /\ (replies > 0 \/ phase = "Drain") /\ Fail /\ UNCHANGED work
FloodQueue == Up /\ replies = Limit /\ Fail /\ UNCHANGED work
FloodPing == Input /\ pings = Burst /\ Fail
FloodSettings == Input /\ settings = Burst /\ Fail
FloodReset == Input /\ stream # "New" /\ resets = Burst /\ Fail
FloodEmpty == Input /\ stream # "New" /\ tiny = Burst /\ Fail
FloodRefused == Input /\ phase = "Open" /\ stream = "Live" /\ sibling /\ local = Burst /\ Fail
Drain == /\ phase = "Drain" /\ (stream = "Live" \/ sibling) /\ Retire /\ sibling' = FALSE
         /\ UNCHANGED <<replies,rates,exit,peer,work>>
Finish == /\ phase = "Drain" /\ ~blocked /\ replies = 0 /\ stream # "Live" /\ ~sibling
          /\ phase' = IF broken THEN "IdleWait" ELSE "Closed"
          /\ UNCHANGED <<streams,flow,replies,rates,away,peer,work>>
Next == Open \/ Second \/ Overflow \/ Data \/ Consume \/ Reset \/ LateData \/ Grant \/ Empty
        \/ Ping \/ Pong \/ Settings \/ Ack \/ Refill \/ Turn \/ Write \/ Block \/ Expire
        \/ Refuse \/ Shutdown \/ Drain \/ Finish \/ FloodQueue \/ FloodPing \/ FloodSettings
        \/ FloodReset \/ FloodEmpty \/ FloodRefused
Safe == /\ conn + buffered + refund = Limit /\ conn >= 0 /\ credit >= 0
        /\ credit + buffered = Limit /\ (stream # "Live" => buffered = 0)
        /\ replies \in 0..Limit /\ work \in 0..Batch /\ away <= 1
        /\ pings <= Burst /\ settings <= Burst /\ resets <= Burst /\ tiny <= Burst /\ local <= Burst
        /\ (phase = "Closed" => stream # "Live" /\ ~sibling /\ replies = 0)
        /\ (phase = "IdleWait" => stream = "Live" \/ replies > 0)
\* Finish is strong: the driver looks at the end of each turn, and the queue is
\* empty then unless the socket is blocked.
Spec == Init /\ [][Next]_vars /\ WF_vars(Write) /\ WF_vars(Grant) /\ WF_vars(Drain)
        /\ SF_vars(Finish) /\ WF_vars(Expire) /\ WF_vars(Turn)
\* A closed connection owes no credit.
Progress == /\ (phase = "Drain" ~> phase = "Closed") /\ (refund > 0 ~> refund = 0 \/ ~Up)
            /\ (replies = Limit ~> replies < Limit) /\ (blocked /\ replies > 0 ~> phase = "Closed")
            /\ (work = Batch ~> work < Batch \/ ~Up)
=============================================================================
