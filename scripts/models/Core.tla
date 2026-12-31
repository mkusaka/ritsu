------------------------------- MODULE Core -------------------------------
EXTENDS Naturals
\* One hot queue. Publishers are interchangeable up to their next operation;
\* helpers are interchangeable, but A owns the queue and the sampled event.
\* A sleeps in its real steps: Arm (bit), Check (look at the queue), Park (CAS),
\* Back (token taken, bit still set), Run. A helper parks in one step that may
\* come after its last look, so it can sleep beside work that arrived since.
\* The offer's direct call to a helper is left out: only the watcher helps.
Publishers == 3
Workers == 3
Own == FALSE
VARIABLES
    \* @type: Str;
    a,
    \* @type: Bool;
    bit,
    \* @type: Bool;
    token,
    \* @type: Int;
    parked,
    \* @type: Int;
    bells,
    \* @type: Int;
    stopped,
    \* @type: Int;
    pending,
    \* @type: Int;
    inserted,
    \* @type: Int;
    tells,
    \* @type: Int;
    wakes,
    \* @type: Int;
    served,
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
\* @type: () => <<Int, Int, Int>>;
helpers == <<parked,bells,stopped>>
\* @type: () => <<Str, Bool, Bool>>;
owner == <<a,bit,token>>
\* @type: () => <<Int, Int, Int, Int, Int>>;
jobs == <<pending,inserted,tells,wakes,served>>
\* @type: () => <<Int, Bool>>;
watch == <<interval,quiet>>
\* @type: () => <<Str, Str, Bool>>;
control == <<phase,event,broken>>
vars == <<owner,helpers,jobs,watch,control>>
Start(fault) == /\ a = "Run" /\ bit = FALSE /\ token = FALSE
                /\ parked = 0 /\ bells = 0 /\ stopped = 0
                /\ pending = 0 /\ inserted = 0 /\ tells = 0 /\ wakes = 0 /\ served = 0
                /\ phase = "Open" /\ event = "Idle" /\ interval = 1 /\ quiet = FALSE /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Active == phase # "Ended"
Work == inserted > served
Running == Workers - 1 > parked + bells + stopped
InGate == a \in {"Arm", "Check", "Park", "Back"}
Asleep == InGate /\ parked + bells = Workers - 1
Stalled == a = "Stop" /\ stopped = Workers - 1
Publish == /\ phase = "Open" /\ pending + inserted < Publishers /\ pending' = pending + 1
           /\ UNCHANGED <<inserted,tells,wakes,served,helpers,owner,watch,control>>
Queue == /\ Active /\ pending > 0 /\ pending' = pending - 1
         /\ inserted' = inserted + 1 /\ tells' = tells + 1
         /\ UNCHANGED <<wakes,served,helpers,owner,watch,control>>
\* A thief can already have removed the entry. The post-unlock ticket survives.
Tell == /\ Active /\ tells > 0 /\ tells' = tells - 1 /\ bit' = FALSE
        /\ wakes' = IF bit THEN wakes + 1 ELSE wakes
        /\ UNCHANGED <<a,token,pending,inserted,served,helpers,watch,control>>
SetToken == /\ Active /\ wakes > 0 /\ wakes' = wakes - 1 /\ token' = TRUE
            /\ UNCHANGED <<a,bit,pending,inserted,tells,served,helpers,watch,control>>
Arm == /\ Active /\ a = "Run" /\ a' = "Arm" /\ bit' = TRUE
       /\ UNCHANGED <<token,jobs,helpers,watch,control>>
Check == /\ Active /\ a = "Arm" /\ ~Work /\ a' = "Check"
         /\ UNCHANGED <<bit,token,jobs,helpers,watch,control>>
\* Work at the look ends the sleep before the token is touched. A stale token
\* then fails the next park once.
Found == /\ Active /\ a = "Arm" /\ Work /\ a' = "Back"
         /\ UNCHANGED <<bit,token,jobs,helpers,watch,control>>
ParkA == /\ Active /\ a = "Check" /\ ~token /\ a' = "Park"
         /\ UNCHANGED <<bit,token,jobs,helpers,watch,control>>
TakeToken == /\ Active /\ a' = "Back" /\ token' = FALSE
             /\ UNCHANGED <<bit,jobs,helpers,watch,control>>
Refused == a = "Check" /\ token /\ TakeToken
WakeA == a = "Park" /\ token /\ TakeToken
Spurious == a = "Park" /\ ~token /\ TakeToken
Leave == /\ quiet' = FALSE /\ interval' = IF interval = 0 THEN 1 ELSE interval
         /\ UNCHANGED <<jobs,control>>
LeaveA == /\ Active /\ a = "Back" /\ a' = "Run" /\ bit' = FALSE
          /\ UNCHANGED <<token,helpers>> /\ Leave
StopA == /\ Active /\ a = "Run" /\ a' = "Stop"
         /\ UNCHANGED <<bit,token,helpers,jobs,watch,control>>
ResumeA == /\ Active /\ a = "Stop" /\ a' = "Run"
           /\ UNCHANGED <<bit,token,helpers,jobs,watch,control>>
ParkB == /\ Active /\ Running /\ parked' = parked + 1
         /\ UNCHANGED <<bells,stopped,owner,jobs,watch,control>>
StopB == /\ Active /\ Running /\ stopped' = stopped + 1
         /\ UNCHANGED <<parked,bells,owner,jobs,watch,control>>
ResumeB == /\ Active /\ stopped > 0 /\ stopped' = stopped - 1
           /\ UNCHANGED <<parked,bells,owner,jobs,watch,control>>
\* Shared: limited wait. Own queues: lookout confirms a stuck owner and offers help.
Patrol == /\ Active /\ Work /\ parked > 0 /\ (IF Own THEN a = "Stop" ELSE ~bit)
          /\ parked' = parked - 1 /\ bells' = bells + 1
          /\ UNCHANGED <<stopped,owner,jobs,watch,control>>
WakeB == /\ Active /\ bells > 0 /\ bells' = bells - 1
         /\ UNCHANGED <<parked,stopped,owner>> /\ Leave
Take == /\ phase = "Open" /\ Work /\ served' = served + 1
        /\ UNCHANGED <<pending,inserted,tells,wakes,owner,helpers,watch,control>>
Poll == a = "Run" /\ Take
Steal == Running /\ Take
Ready == /\ phase = "Open" /\ event = "Idle" /\ event' = "Ready"
         /\ UNCHANGED <<owner,helpers,jobs,watch,phase,broken>>
WorkerIO == /\ Active /\ event = "Ready" /\ (IF Own THEN a # "Stop" ELSE ~Stalled)
            /\ event' = "Sent" /\ UNCHANGED <<owner,helpers,jobs,watch,phase,broken>>
Look == /\ Active /\ interval # 0 /\ quiet' = Asleep
        /\ interval' = IF quiet /\ Asleep THEN 0 ELSE 10
        /\ event' = IF (IF Own THEN a = "Stop" ELSE Stalled) /\ interval = 10 /\ event = "Ready"
                     THEN "Sent" ELSE event
        /\ UNCHANGED <<owner,helpers,jobs,phase,broken>>
Shutdown == /\ phase = "Open" /\ phase' = "Closing"
            /\ UNCHANGED <<owner,helpers,jobs,watch,event,broken>>
Deadline == /\ phase = "Closing" /\ phase' = "Ended"
            /\ pending' = 0 /\ inserted' = served /\ tells' = 0 /\ wakes' = 0
            /\ event' = IF event = "Ready" /\ ~(broken /\ a = "Stop") THEN "Closed" ELSE event
            /\ UNCHANGED <<owner,helpers,watch,served,broken>>
Next == Publish \/ Queue \/ Tell \/ SetToken \/ Arm \/ Check \/ Found \/ ParkA \/ Refused \/ WakeA \/ Spurious \/ LeaveA
        \/ StopA \/ ResumeA \/ ParkB \/ StopB \/ ResumeB \/ Patrol \/ WakeB \/ Poll \/ Steal
        \/ Ready \/ WorkerIO \/ Look \/ Shutdown \/ Deadline
Safe == /\ (interval = 0 \/ quiet => Asleep) /\ (bit => InGate)
        /\ served <= inserted /\ inserted + pending <= Publishers /\ tells + wakes <= inserted
        /\ parked + bells + stopped < Workers
        /\ (Work /\ a \in {"Check","Park"} => tells > 0 \/ wakes > 0 \/ token)
        /\ (~Active => ~Work /\ pending + tells + wakes = 0 /\ event # "Ready")
Spec == Init /\ [][Next]_vars /\ WF_vars(Queue) /\ WF_vars(Tell) /\ WF_vars(SetToken)
        /\ WF_vars(Deadline) /\ WF_vars(WakeA) /\ WF_vars(WakeB) /\ WF_vars(LeaveA)
        /\ WF_vars(Check \/ Found) /\ WF_vars(ParkA \/ Refused)
        /\ SF_vars(Patrol) /\ SF_vars(Poll \/ Steal) /\ SF_vars(WorkerIO) /\ WF_vars(Look)
Progress == /\ (phase = "Closing" ~> ~Active) /\ (event = "Ready" ~> event # "Ready")
            /\ (pending > 0 ~> pending = 0) /\ (tells + wakes > 0 ~> tells + wakes = 0)
            /\ (Work /\ Asleep ~> ~Asleep \/ ~Work)
            /\ (<>([]Stalled) \/ (Work ~> ~Work))
=============================================================================
