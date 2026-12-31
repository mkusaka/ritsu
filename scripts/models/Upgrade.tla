----------------------------- MODULE Upgrade -----------------------------
EXTENDS Naturals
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
    \* @type: Int;
    early,
    \* @type: Int;
    consumed,
    \* @type: Int;
    connections,
    \* @type: Bool;
    broken
\* @type: () => <<Bool, Bool>>;
http == <<flushed,accepted>>
\* @type: () => <<Int, Int>>;
bytes == <<early,consumed>>
\* @type: () => <<Bool, Int>>;
ws == <<peer,frames>>
\* @type: () => <<Int, Bool>>;
seat == <<connections,broken>>
vars == <<phase,http,bytes,ws,seat>>
Start(fault) == /\ phase = "HTTP" /\ flushed = FALSE /\ accepted = FALSE
                /\ peer = FALSE /\ frames = 0 /\ early = 0 /\ consumed = 0
                /\ connections = 1 /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Answer(n) == /\ ~accepted /\ accepted' = TRUE /\ early' = n
             /\ UNCHANGED <<phase,flushed,ws,consumed,seat>>
Reply == phase = "HTTP" /\ Answer(0)
Coalesced == phase = "HTTP" /\ Answer(2)
Flush == /\ phase = "HTTP" /\ ~flushed /\ flushed' = TRUE
         /\ UNCHANGED <<phase,accepted,ws,bytes,seat>>
Switch == /\ phase = "HTTP" /\ accepted /\ (flushed \/ broken) /\ phase' = "WS"
          /\ UNCHANGED <<http,ws,bytes,seat>>
\* A close that starts here does not lose what the peer sent before.
ReadEarly == /\ phase \in {"WS","Closing"} /\ consumed < early /\ consumed' = consumed + 1
             /\ UNCHANGED <<phase,http,ws,early,seat>>
Local == /\ phase = "WS" /\ phase' = "Closing"
         /\ UNCHANGED <<http,ws,bytes,seat>>
Peer == /\ phase \in {"WS", "Closing"} /\ ~peer /\ consumed = early
        /\ peer' = TRUE /\ phase' = "Closing" /\ UNCHANGED <<http,frames,bytes,seat>>
Send == /\ phase = "Closing" /\ frames = 0 /\ frames' = frames + 1
        /\ UNCHANGED <<phase,http,peer,bytes,seat>>
Complete == /\ phase = "Closing" /\ frames = 1 /\ peer /\ phase' = "Closed"
            /\ UNCHANGED <<http,ws,bytes,seat>>
Timeout == /\ phase = "Closing" /\ (~peer \/ frames = 0) /\ phase' = "TimedOut"
           /\ UNCHANGED <<http,ws,bytes,seat>>
\* The counted server task owns the stream throughout this cut, even on abort.
Drop == /\ connections = 1 /\ connections' = connections - 1 /\ phase' = "Gone"
        /\ UNCHANGED <<http,ws,bytes,broken>>
Next == Reply \/ Coalesced \/ Flush \/ Switch \/ ReadEarly \/ Local \/ Peer \/ Send \/ Complete \/ Timeout \/ Drop
Safe == /\ (phase \notin {"HTTP","Gone"} => accepted /\ flushed) /\ frames <= 1
        /\ (phase = "Closed" => peer /\ frames = 1)
        /\ (connections = 1 <=> phase # "Gone") /\ consumed <= early
        /\ (peer => consumed = early)
Domain == /\ phase \in {"HTTP","WS","Closing","Closed","TimedOut","Gone"}
          /\ accepted \in BOOLEAN /\ flushed \in BOOLEAN /\ peer \in BOOLEAN
          /\ frames \in 0..1 /\ connections \in 0..1 /\ early \in {0,2} /\ consumed \in 0..2
          /\ broken = FALSE
Inductive == Domain /\ Safe /\ (phase = "HTTP" => ~peer /\ consumed = 0)
Arbitrary == Inductive
Spec == Init /\ [][Next]_vars /\ WF_vars(Flush) /\ WF_vars(Switch)
        /\ WF_vars(Timeout \/ Complete) /\ WF_vars(phase \in {"Closed","TimedOut"} /\ Drop)
Progress == /\ (accepted ~> flushed \/ phase = "Gone") /\ (accepted ~> phase # "HTTP")
            /\ (phase = "Closing" ~> phase = "Gone")
=============================================================================
