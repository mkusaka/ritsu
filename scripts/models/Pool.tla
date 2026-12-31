------------------------------ MODULE Pool -------------------------------
EXTENDS Naturals
\* Two sockets, two requests, any number of rounds. Answer 0 = none yet, 3 = bytes
\* the server sent without a request. stray: 0 = no such bytes, 1 = there before the
\* checkout was decided, 2 = after it. HTTP/1 cannot tell the last from an answer.
Ids == 1..2
VARIABLES
    \* @type: Int -> Str;
    state,
    \* @type: Int -> Int;
    req,
    \* @type: Int -> Int;
    attempts,
    \* @type: Int -> Int;
    stray,
    \* @type: Int -> Bool;
    sent,
    \* @type: Int -> Int;
    answer,
    \* @type: Bool;
    broken
vars == <<state,req,attempts,stray,sent,answer,broken>>
Start(fault) == /\ state = [i \in Ids |-> "Cached"] /\ req = [i \in Ids |-> 0]
                /\ attempts = [i \in Ids |-> 0] /\ stray = [i \in Ids |-> 0]
                /\ sent = [i \in Ids |-> FALSE] /\ answer = [i \in Ids |-> 0] /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Move(i, s) == state' = [state EXCEPT ![i] = s]
Take(i, r) == /\ req[3-i] # r /\ Move(i, "Probe")
              /\ req' = [req EXCEPT ![i] = r] /\ UNCHANGED <<attempts,stray,sent,answer,broken>>
Checkout == \E i,r \in Ids : state[i] = "Cached" /\ Take(i,r)
\* A complete unsolicited message at every cut, including right after the look.
Inject == \E i \in Ids : /\ stray[i] = 0 /\ state[i] \notin {"Discard","Spent"}
                         /\ stray' = [stray EXCEPT ![i] = IF state[i] \in {"Upload","EOF"} THEN 2 ELSE 1]
                         /\ UNCHANGED <<state,req,attempts,sent,answer,broken>>
\* An interrupted look says nothing about the socket. The second one gives up.
Interrupt == \E i \in Ids : /\ state[i] = "Probe" /\ attempts[i] < 2
                            /\ attempts' = [attempts EXCEPT ![i] = @ + 1]
                            /\ UNCHANGED <<state,req,stray,sent,answer,broken>>
Change(i, s) == /\ Move(i,s) /\ attempts' = [attempts EXCEPT ![i] = 0]
                /\ UNCHANGED <<req,stray,sent,answer,broken>>
Looks(i) == state[i] = "Probe" /\ attempts[i] < 2
SeeStray(i) == Looks(i) /\ stray[i] # 0 /\ Change(i,"Discard")
SeeEnd(i) == Looks(i) /\ stray[i] = 0 /\ Change(i,"Discard")
GiveUp(i) == state[i] = "Probe" /\ attempts[i] = 2 /\ Change(i,"Discard")
Lend(i) == Looks(i) /\ stray[i] = 0 /\ Change(i,"Upload")
Stray == \E i \in Ids : state[i] = "Probe" /\ SeeStray(i)
End == \E i \in Ids : state[i] = "Probe" /\ SeeEnd(i)
Exhaust == \E i \in Ids : state[i] = "Probe" /\ GiveUp(i)
Borrow == \E i \in Ids : state[i] = "Probe" /\ Lend(i)
HalfClose == \E i \in Ids : state[i] = "Upload" /\ Change(i,"EOF")
Reply(i) == /\ state[i] \in {"Upload","EOF"}
            /\ Move(i, IF state[i] = "EOF" THEN "Spent" ELSE "Returned")
            /\ sent' = [sent EXCEPT ![i] = ~(broken /\ state[i] = "EOF")]
            /\ answer' = [answer EXCEPT ![i] = IF stray[i] = 2 THEN 3 ELSE req[i]]
            /\ UNCHANGED <<req,attempts,stray,broken>>
Finish == \E i \in Ids : state[i] \in {"Upload","EOF"} /\ Reply(i)
Again(i, s) == /\ state[i] = "Returned" /\ Move(i,"Cached") /\ req' = [req EXCEPT ![i] = 0]
               /\ answer' = [answer EXCEPT ![i] = 0] /\ sent' = [sent EXCEPT ![i] = FALSE]
               /\ stray' = [stray EXCEPT ![i] = s] /\ UNCHANGED <<attempts,broken>>
Reuse == \E i \in Ids : answer[i] # 3 /\ Again(i, stray[i])
\* The unsolicited message took the place of the answer, which now is one too many.
\* If it comes later, that is Reuse followed by Inject.
Displace == \E i \in Ids : answer[i] = 3 /\ Again(i, 1)
Next == Checkout \/ Inject \/ Interrupt \/ Stray \/ End \/ Exhaust \/ Borrow \/ HalfClose \/ Finish \/ Reuse \/ Displace
Over(i) == state[i] \in {"Returned","Spent"}
Safe == /\ (req[1] # 0 => req[1] # req[2])
        /\ \A i \in Ids : /\ (Over(i) => sent[i])
                           /\ (answer[i] \in Ids => answer[i] = req[i])
                           /\ (answer[i] = 3 => stray[i] = 2)
                           \* Bytes from before the decision never reach a request.
                           /\ (state[i] \in {"Upload","EOF"} => stray[i] # 1)
\* This stronger property must fail: HTTP/1 has no origin tag for bytes after checkout.
NoUnsolicited == \A i \in Ids : answer[i] # 3
Domain == /\ state \in [Ids -> {"Cached","Probe","Upload","EOF","Discard","Returned","Spent"}]
          /\ req \in [Ids -> 0..2] /\ attempts \in [Ids -> 0..2] /\ stray \in [Ids -> 0..2]
          /\ sent \in [Ids -> BOOLEAN] /\ answer \in [Ids -> 0..3] /\ broken = FALSE
Inductive == /\ Domain /\ Safe
             /\ \A i \in Ids : /\ (state[i] = "Cached" <=> req[i] = 0)
                                /\ (Over(i) <=> answer[i] # 0)
                                /\ (stray[i] = 2 => state[i] \in {"Upload","EOF"} \/ answer[i] = 3)
Arbitrary == Inductive
Spec == /\ Init /\ [][Next]_vars
        /\ \A i \in Ids : /\ WF_vars(SeeStray(i) \/ SeeEnd(i) \/ GiveUp(i) \/ Lend(i))
                           /\ WF_vars(Reply(i))
Progress == \A i \in Ids : /\ (state[i] = "Probe" ~> state[i] # "Probe")
                           /\ (state[i] \in {"Upload","EOF"} ~> sent[i])
=============================================================================
