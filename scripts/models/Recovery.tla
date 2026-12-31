------------------------------ MODULE Recovery ------------------------------
EXTENDS Naturals
\* One HTTP/1 connection with an integer clock, and the other seats of its server. The
\* peer picks every event and its time. No connection arrives any more: this is the time
\* after an overload. The constants are small, B is the formula to use with real ones.
Cap == 2      \* max_connections
Setup == 1    \* setup_timeout
Idle == 2     \* idle_timeout
Header == 1   \* header_timeout
Wait == 2     \* body_timeout, for each piece
Total == 3    \* body_total_timeout
Early == 2    \* grace of min_body_rate; one piece buys one tick
Pieces == 2   \* a body up to max_body_bytes
Work == 1     \* the handler, a limit that only the application can give
Write == 2    \* write_timeout, for each partial write
Grace == 2    \* grace of min_response_rate; one part buys one tick
Parts == 2    \* the largest response
Drain == 1    \* drain_timeout
Age == 3      \* max_connection_age
Least(a, b) == IF a < b THEN a ELSE b
Body == Least(Total, Early + Pieces)
Reply == Grace + Parts
Exchange == Body + Work + Reply
\* The head of the last response but one is written before Age, perhaps before the handler
\* reads the body. After it come the rest of that exchange, the drain, an empty line and a
\* head, each at its limit, the last exchange, and the end.
B == Setup + (Age - 1) + Exchange + Drain + 2 * (Idle + Header) + Exchange + Write + Drain
Stream == 3   \* HTTP/2: the whole time of a stream
\* "rate" is also a WebSocket send: a new limit for each byte. "http2" has a total for a
\* response without end, but no greatest age.
Missing == {"none","rate","endless","body","age","upgrade","http2"}
VARIABLES
    \* @type: Str;
    phase,
    \* @type: Str;
    missing,
    \* @type: Bool;
    broken,
    \* @type: Int;
    others,
    \* @type: Int;
    seats,
    \* @type: Int;
    charge,
    \* @type: Int;
    spent,
    \* @type: Bool;
    again,
    \* @type: Int;
    credit,
    \* @type: Int;
    todo,
    \* @type: Int;
    waited,
    \* @type: Int;
    left,
    \* @type: Bool;
    blank,
    \* @type: Bool;
    begun,
    \* @type: Bool;
    last,
    \* @type: Int;
    age,
    \* @type: Int;
    hold
vars == <<phase,missing,broken,others,seats,charge,spent,again,credit,todo,waited,left,blank,begun,last,age,hold>>
Start(fault) == /\ phase = "Queue" /\ broken = fault /\ others \in {Cap - 1, Cap}
                /\ seats = others /\ charge = 0 /\ spent = 0 /\ again = FALSE
                /\ credit = Grace /\ todo = 0 /\ waited = 0 /\ left = 0
                /\ blank = FALSE /\ begun = FALSE /\ last = FALSE /\ age = 0 /\ hold = 0
Init == Start(FALSE) /\ missing \in Missing
\* An interrupted write counted as progress (decision 0244).
Defect == Start(TRUE) /\ missing = "none"
Held == phase \notin {"Queue","Gone"}
\* The limit of the wait has passed. Every phase is here, so TLC stops at a new one.
Due == CASE phase = "Queue" -> FALSE
         [] phase = "Setup" -> spent >= Setup
         [] phase = "Idle" -> spent >= Idle
         [] phase = "Head" -> spent >= Header
         [] phase = "Body" -> \/ spent >= Wait
                              \/ missing # "body" /\ waited >= Least(Total, Early + Pieces - left)
         [] phase = "Handler" -> spent >= Work
         [] phase \in {"Write","Flush"} -> spent >= Write \/ (missing # "rate" /\ credit = 0)
                                              \/ (missing = "http2" /\ waited >= Stream)
         [] phase = "Drain" -> spent >= Drain
         [] phase = "Close" -> spent >= Write
         [] phase = "Linger" -> spent >= Drain
         [] phase = "Upgraded" -> FALSE
         [] phase = "Gone" -> FALSE
\* Time stops at a limit until the task has run: assume a prompt scheduler.
Tick == /\ Held /\ ~Due /\ hold' = Least(hold + 1, B + 1)
        /\ spent' = IF phase = "Upgraded" THEN 0 ELSE spent + 1
        /\ again' = FALSE
        /\ age' = IF phase = "Setup" THEN 0 ELSE Least(age + 1, Age)
        /\ credit' = IF phase \in {"Write","Flush"} /\ missing # "rate" THEN credit - 1 ELSE credit
        /\ waited' = IF (phase = "Body" /\ missing # "body")
                        \/ (phase \in {"Write","Flush"} /\ missing = "http2") THEN waited + 1 ELSE waited
        /\ UNCHANGED <<phase,missing,broken,others,seats,charge,todo,left,blank,begun,last>>
Leave == /\ others > 0 /\ others' = others - 1 /\ seats' = seats - 1
         /\ UNCHANGED <<phase,missing,broken,charge,spent,again,credit,todo,waited,left,blank,begun,last,age,hold>>
To(p) == phase' = p /\ spent' = 0 /\ again' = FALSE
Kept == UNCHANGED <<missing,broken,others,seats,charge,age,hold>>
Admit == /\ phase = "Queue" /\ seats < Cap /\ To("Setup") /\ seats' = seats + 1
         /\ UNCHANGED <<missing,broken,others,charge,credit,todo,waited,left,blank,begun,last,age,hold>>
Ready == phase = "Setup" /\ To("Idle") /\ Kept /\ UNCHANGED <<credit,todo,waited,left,blank,begun,last>>
First == phase = "Idle" /\ To("Head") /\ Kept /\ UNCHANGED <<credit,todo,waited,left,blank,begun,last>>
\* One empty line for each head. The next one is malformed.
Blank == /\ phase = "Head" /\ ~blank /\ To("Idle") /\ blank' = TRUE
         /\ Kept /\ UNCHANGED <<credit,todo,waited,left,begun,last>>
Request(p, n) == /\ To(p) /\ left' = n /\ waited' = 0 /\ credit' = Grace /\ blank' = FALSE
                 /\ Kept /\ UNCHANGED <<todo,last>> /\ begun' = FALSE
Parsed == phase = "Head" /\ Request("Handler", 0)
Upload == phase = "Head" /\ Request("Body", Pieces)
Old == missing \notin {"age","http2"} /\ age >= Age
\* Write the head of a streamed response before the handler reads or works. This decides
\* whether the response is the last one. Its bytes count with the rest of the response.
Answer == /\ phase \in {"Body","Handler"} /\ ~begun /\ begun' = TRUE /\ last' = (last \/ Old)
          /\ Kept /\ UNCHANGED <<phase,spent,again,credit,todo,waited,left,blank>>
Piece == /\ phase = "Body" /\ left' = IF missing = "body" THEN left ELSE left - 1
         /\ To(IF left' = 0 THEN "Handler" ELSE "Body")
         /\ Kept /\ UNCHANGED <<credit,todo,waited,blank,begun,last>>
Send(n, end) == /\ To("Write") /\ todo' = n /\ last' = end /\ charge' = charge + 1
                /\ waited' = 0 /\ left' = 0 /\ blank' = FALSE /\ begun' = FALSE
                /\ UNCHANGED <<missing,broken,others,seats,credit,age,hold>>
Respond == phase = "Handler" /\ Send(Parts, last \/ (~begun /\ Old))
\* The short answer to a bad head uses the allowance of the message before it.
Malformed == phase = "Head" /\ Send(1, TRUE)
Upgrade == /\ phase = "Handler" /\ missing = "upgrade" /\ To("Upgraded")
           /\ Kept /\ UNCHANGED <<credit,todo,waited,left,blank,begun,last>>
Take == /\ phase = "Write" /\ todo' = IF missing \in {"endless","http2"} THEN todo ELSE todo - 1
        /\ credit' = Least(credit + 1, Grace + Parts + 1)
        /\ To(IF todo' = 0 THEN "Flush" ELSE "Write")
        /\ Kept /\ UNCHANGED <<waited,left,blank,begun,last>>
Flushed == /\ phase = "Flush" /\ To(IF last THEN "Close" ELSE "Drain") /\ charge' = charge - 1
           /\ UNCHANGED <<missing,broken,others,seats,credit,todo,waited,left,blank,begun,last,age,hold>>
Drained == phase = "Drain" /\ To("Idle") /\ Kept /\ UNCHANGED <<credit,todo,waited,left,blank,begun,last>>
Closed == /\ phase = "Close" /\ To("Linger") /\ UNCHANGED seats
          /\ UNCHANGED <<missing,broken,others,charge,credit,todo,waited,left,blank,begun,last,age,hold>>
\* A byte that ends no wait: part of a head, unread input. It changes no deadline.
Trickle == phase \in {"Head","Drain","Linger"} /\ UNCHANGED vars
Free == /\ To("Gone") /\ seats' = seats - 1 /\ charge' = 0
        /\ UNCHANGED <<missing,broken,others,credit,todo,waited,left,blank,begun,last,age,hold>>
End == To("Close") /\ last' = TRUE /\ Kept /\ UNCHANGED <<credit,todo,waited,left,blank,begun>>
\* The server sees the end of the input only where it reads.
HalfClose == \/ phase \in {"Setup","Head","Body","Linger"} /\ Free
             \/ phase \in {"Idle","Drain"} /\ End
\* The handler sees a lost peer at its next read or write.
Disconnect == phase \notin {"Queue","Handler","Gone"} /\ Free
\* A poll that gave no answer. It leaves the deadline as it is and gets one more turn.
Interrupt == /\ phase \notin {"Queue","Handler","Upgraded","Gone"} /\ ~again /\ again' = TRUE
             /\ spent' = IF broken /\ phase = "Write" THEN 0 ELSE spent
             /\ credit' = IF broken /\ phase = "Write" THEN Grace ELSE credit
             /\ Kept /\ UNCHANGED <<phase,todo,waited,left,blank,begun,last>>
\* HTTP/2 ends the stream and keeps the connection.
Lapsed == missing = "http2" /\ phase \in {"Write","Flush"} /\ waited >= Stream
Expire == /\ phase # "Handler" /\ Due
          /\ \/ phase \in {"Setup","Write","Flush","Close","Linger"} /\ ~Lapsed /\ Free
             \/ /\ Lapsed /\ To("Idle") /\ charge' = charge - 1 /\ waited' = 0
                /\ UNCHANGED <<missing,broken,others,seats,credit,todo,left,blank,begun,last,age,hold>>
             \/ phase \in {"Idle","Drain"} /\ End
             \/ phase = "Head" /\ Send(1, TRUE)
             \/ phase = "Body" /\ To("Handler") /\ last' = TRUE
                /\ Kept /\ UNCHANGED <<credit,todo,waited,left,blank,begun>>
Next == Tick \/ Leave \/ Admit \/ Ready \/ First \/ Blank \/ Parsed \/ Upload \/ Answer \/ Piece \/ Respond
        \/ Malformed \/ Upgrade \/ Take \/ Flushed \/ Drained \/ Closed \/ HalfClose \/ Disconnect
        \/ Trickle \/ Interrupt \/ Expire
Bounded(what) == missing = what => hold <= B
Safe == /\ seats = others + (IF Held THEN 1 ELSE 0) /\ seats <= Cap
        /\ charge = (IF phase \in {"Write","Flush"} THEN 1 ELSE 0)
        /\ Bounded("none")
\* These must fail. The first shows that B is exact, the others what a missing limit costs.
Slack == missing = "none" => hold < B
NoRate == Bounded("rate")
NoEnd == Bounded("endless")
NoBody == Bounded("body")
NoAge == Bounded("age")
NoUpgradeLimit == Bounded("upgrade")
NoAgeHttp2 == Bounded("http2")
\* Time goes on although a peer can do much in one instant. The handler ends, and the other
\* connections leave, for which this model is the argument.
Spec == /\ Init /\ [][Next]_vars /\ SF_vars(Tick) /\ WF_vars(Expire)
        /\ WF_vars(Respond) /\ WF_vars(Admit) /\ WF_vars(Leave)
Progress == /\ (phase = "Queue" /\ missing \in {"none","rate"}) ~> (phase = "Gone")
            /\ (phase = "Write" /\ missing = "http2") ~> (phase # "Write")
=============================================================================
