----------------------------- MODULE Upgrade -----------------------------
EXTENDS Naturals
\* One HTTP/1.1 request, a valid 101 (possibly early) and a WebSocket.
\* Only close control traffic after handoff. Ignore payload and masking.
VARIABLES
    \* @type: Str;
    phase,
    \* @type: Bool;
    flushed,
    \* @type: Bool;
    accepted,
    \* @type: Bool;
    peer,
    \* @type: Int;
    frames,
    \* @type: Bool;
    broken
vars == <<phase,flushed,accepted,peer,frames,broken>>
Start(fault) == /\ phase = "HTTP" /\ flushed = FALSE /\ accepted = FALSE
                /\ peer = FALSE /\ frames = 0 /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Reply == /\ phase = "HTTP" /\ accepted' = TRUE
         /\ UNCHANGED <<phase,flushed,peer,frames,broken>>
Flush == /\ phase = "HTTP" /\ flushed' = TRUE
         /\ UNCHANGED <<phase,accepted,peer,frames,broken>>
\* 1f08d75b: the response alone used to authorize the protocol switch.
Switch == /\ phase = "HTTP" /\ accepted /\ (flushed \/ broken) /\ phase' = "WS"
          /\ UNCHANGED <<flushed,accepted,peer,frames,broken>>
Local == /\ phase = "WS" /\ phase' = "Closing"
         /\ UNCHANGED <<flushed,accepted,peer,frames,broken>>
Peer == /\ phase \in {"WS", "Closing"} /\ peer' = TRUE /\ phase' = "Closing"
        /\ UNCHANGED <<flushed,accepted,frames,broken>>
Send == /\ phase = "Closing" /\ frames = 0 /\ frames' = frames + 1
        /\ UNCHANGED <<phase,flushed,accepted,peer,broken>>
Complete == /\ phase = "Closing" /\ frames = 1 /\ peer /\ phase' = "Closed"
            /\ UNCHANGED <<flushed,accepted,peer,frames,broken>>
Timeout == /\ phase = "Closing" /\ (~peer \/ frames = 0) /\ phase' = "TimedOut"
           /\ UNCHANGED <<flushed,accepted,peer,frames,broken>>
Next == Reply \/ Flush \/ Switch \/ Local \/ Peer \/ Send \/ Complete \/ Timeout
Safe == /\ (phase # "HTTP" => accepted /\ flushed) /\ frames <= 1
        /\ (phase = "Closed" => peer /\ frames = 1)
\* Assume successful flush when still in HTTP, eventual clock/close turns;
\* no obligation to reply, initiate close or accept a write in WebSocket.
Spec == Init /\ [][Next]_vars /\ WF_vars(Flush) /\ WF_vars(Switch)
        /\ WF_vars(Timeout \/ Complete)
Progress == /\ (accepted ~> flushed) /\ (accepted ~> phase # "HTTP")
            /\ (phase = "Closing" ~> phase \in {"Closed", "TimedOut"})
=============================================================================
