------------------------------- MODULE Core -------------------------------
EXTENDS Naturals
\* One admission to worker A; B may steal. An event belongs to A's queue.
\* Stop is inside user code, not sleep. Delay/interruption may stutter forever.
VARIABLES
    \* @type: Str;
    a,
    \* @type: Str;
    b,
    \* @type: Str;
    job,
    \* @type: Str;
    event,
    \* @type: Str;
    phase,
    \* @type: Int;
    interval,
    \* @type: Bool;
    quiet,
    \* @type: Bool;
    broken
vars == <<a,b,job,event,phase,interval,quiet,broken>>
Start(fault) ==
    /\ a = "Run" /\ b = "Run" /\ job = "Empty" /\ event = "Idle"
    /\ phase = "Open" /\ interval = 1 /\ quiet = FALSE /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Asleep(x) == x = "Park" \/ x = "Bell"
Both == Asleep(a) /\ Asleep(b)
Stalled == a = "Stop" /\ b = "Stop"
Outstanding == job \in {"Publish", "Queue"}
Publish == /\ phase = "Open" /\ job = "Empty" /\ job' = "Publish"
           /\ UNCHANGED <<a,b,event,phase,interval,quiet,broken>>
Queue == /\ job = "Publish" /\ job' = "Queue"
         /\ a' = IF a = "Park" THEN "Bell" ELSE a
         /\ UNCHANGED <<b,event,phase,interval,quiet,broken>>
ParkA == /\ a = "Run" /\ job # "Queue" /\ a' = "Park"
         /\ UNCHANGED <<b,job,event,phase,interval,quiet,broken>>
ParkB == /\ b = "Run" /\ job # "Queue" /\ b' = "Park"
         /\ UNCHANGED <<a,job,event,phase,interval,quiet,broken>>
Leave == /\ quiet' = FALSE /\ interval' = IF interval = 0 THEN 1 ELSE interval
         /\ UNCHANGED <<job,event,phase,broken>>
WakeA == /\ a = "Bell" /\ a' = "Run" /\ UNCHANGED b /\ Leave
WakeB == /\ b = "Bell" /\ b' = "Run" /\ UNCHANGED a /\ Leave
StopA == /\ a = "Run" /\ a' = "Stop" /\ UNCHANGED <<b,job,event,phase,interval,quiet,broken>>
StopB == /\ b = "Run" /\ b' = "Stop" /\ UNCHANGED <<a,job,event,phase,interval,quiet,broken>>
ResumeA == /\ a = "Stop" /\ a' = "Run" /\ UNCHANGED <<b,job,event,phase,interval,quiet,broken>>
ResumeB == /\ b = "Stop" /\ b' = "Run" /\ UNCHANGED <<a,job,event,phase,interval,quiet,broken>>
\* Worker patrol on the limited wait; no need to unpark a stopped owner.
Patrol == /\ job = "Queue" /\ b = "Park" /\ b' = "Bell"
          /\ UNCHANGED <<a,job,event,phase,interval,quiet,broken>>
Claim == /\ job = "Queue" /\ job' = "Done"
         /\ UNCHANGED <<a,b,event,phase,interval,quiet,broken>>
Poll == a = "Run" /\ Claim
Steal == b = "Run" /\ Claim
Ready == /\ phase = "Open" /\ event = "Idle" /\ event' = "Ready"
         /\ UNCHANGED <<a,b,job,phase,interval,quiet,broken>>
WorkerIO == /\ event = "Ready" /\ ~Stalled /\ event' = "Sent"
            /\ UNCHANGED <<a,b,job,phase,interval,quiet,broken>>
\* Equal turn samples under total stall. 0 is rest. First look is baseline only.
Look == /\ interval # 0 /\ quiet' = Both
        /\ interval' = IF quiet /\ Both THEN 0 ELSE 10
        /\ event' = IF Stalled /\ interval = 10 /\ event = "Ready" THEN "Sent" ELSE event
        /\ UNCHANGED <<a,b,job,phase,broken>>
Shutdown == /\ phase = "Open" /\ phase' = "Closing"
            /\ UNCHANGED <<a,b,job,event,interval,quiet,broken>>
\* 0339: at the deadline the lookout used to leave the driver open.
Deadline == /\ phase = "Closing" /\ phase' = "Ended"
            /\ job' = IF Outstanding THEN "Cancel" ELSE job
            /\ event' = IF event = "Ready" /\ ~(broken /\ a = "Stop") THEN "Closed" ELSE event
            /\ UNCHANGED <<a,b,interval,quiet,broken>>
Step == Publish \/ Queue \/ ParkA \/ ParkB \/ WakeA \/ WakeB \/ StopA \/ StopB
        \/ ResumeA \/ ResumeB \/ Patrol \/ Poll \/ Steal \/ Ready \/ WorkerIO \/ Look \/ Shutdown \/ Deadline
Next == /\ phase # "Ended" /\ Step
Safe == /\ (interval = 0 => Both) /\ (quiet => Both)
        /\ (job = "Queue" => a # "Park")
        /\ (job = "Cancel" => phase = "Ended")
        /\ (phase = "Ended" => ~Outstanding /\ event # "Ready")
\* Fair publication, timer ticks, bell receipt, worker turns when available,
\* and shutdown clock. No assumption that either stopped worker returns.
Spec == Init /\ [][Next]_vars /\ WF_vars(Queue) /\ WF_vars(Deadline)
        /\ WF_vars(phase # "Ended" /\ WakeA) /\ WF_vars(phase # "Ended" /\ WakeB) /\ WF_vars(Patrol)
        /\ SF_vars(Poll \/ Steal) /\ SF_vars(WorkerIO) /\ WF_vars(phase # "Ended" /\ Look)
Progress == /\ (phase = "Closing" ~> phase = "Ended")
            /\ (event = "Ready" ~> event # "Ready")
            /\ (job = "Publish" ~> job \in {"Queue", "Cancel"})
            /\ (job = "Queue" /\ Both ~> ~Both \/ job = "Cancel")
            /\ (<>([]Stalled) \/ (job = "Queue" ~> job \in {"Done", "Cancel"}))
=============================================================================
