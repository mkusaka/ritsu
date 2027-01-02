------------------------------ MODULE Worker ------------------------------
EXTENDS Naturals
\* Two successive one-worker runtimes, same seat index, distinct join rights.
\* Main never replaces a worker in a live runtime. Exits::leave reports before
\* the thread returns (TLS destructors); only join reaps the OS thread.
VARIABLES
    \* @type: Str;
    worker,
    \* @type: Int;
    generation,
    \* @type: Bool;
    ending,
    \* @type: Bool;
    token,
    \* @type: Bool;
    returned,
    \* @type: Bool;
    broken
vars == <<worker,generation,ending,token,returned,broken>>
Start(fault) == /\ worker = "New" /\ generation = 0 /\ ending = FALSE /\ token = FALSE
                /\ returned = FALSE /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Spawn == /\ worker = "New" /\ worker' = "Spawned"
         /\ UNCHANGED <<generation,ending,token,returned,broken>>
Enter == /\ worker = "Spawned" /\ worker' = "Running"
         /\ UNCHANGED <<generation,ending,token,returned,broken>>
Park == /\ worker = "Running" /\ ~ending /\ ~token /\ worker' = "Parked"
        /\ UNCHANGED <<generation,ending,token,returned,broken>>
Shutdown == /\ ~ending /\ worker \in {"Spawned","Running","Parked"}
            /\ ending' = TRUE /\ token' = TRUE /\ UNCHANGED <<worker,generation,returned,broken>>
Wake == /\ worker = "Parked" /\ token /\ worker' = "Running" /\ token' = FALSE
        /\ UNCHANGED <<generation,ending,returned,broken>>
Exit == /\ worker = "Running" /\ ending /\ worker' = "Exited" /\ token' = FALSE
        /\ UNCHANGED <<generation,ending,returned,broken>>
ThreadReturn == /\ worker = "Exited" /\ ~returned /\ returned' = TRUE
                /\ UNCHANGED <<worker,generation,ending,token,broken>>
\* The control trusts the retirement report as if it were a successful join.
Reap == /\ worker = "Exited" /\ (returned \/ broken) /\ worker' = "Reaped"
        /\ UNCHANGED <<generation,ending,token,returned,broken>>
Replace == /\ worker = "Reaped" /\ returned /\ generation = 0
           /\ worker' = "Spawned" /\ generation' = 1 /\ ending' = FALSE /\ token' = FALSE /\ returned' = FALSE
           /\ UNCHANGED broken
Next == Spawn \/ Enter \/ Park \/ Shutdown \/ Wake \/ Exit \/ ThreadReturn \/ Reap \/ Replace
Safe == /\ (worker = "Reaped" => returned)
        /\ (worker = "Parked" /\ ending => token)
        /\ (worker \in {"Exited","Reaped"} => ending /\ ~token)
Spec == Init /\ [][Next]_vars /\ WF_vars(Enter) /\ WF_vars(Wake)
        /\ WF_vars(Exit) /\ WF_vars(ThreadReturn) /\ WF_vars(Reap)
Progress == ending ~> (worker = "Reaped" /\ returned)
=============================================================================
