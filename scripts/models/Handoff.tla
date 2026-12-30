---------------------------- MODULE Handoff -----------------------------
EXTENDS Naturals
\* One seat held by the old scope observer, one older scope reservation A,
\* one optional retry B. First replacement wake may panic; later ones return.
VARIABLES
    \* @type: Str;
    seat,
    \* @type: Str;
    head,
    \* @type: Str;
    tail,
    \* @type: Bool;
    bound,
    \* @type: Int;
    calls,
    \* @type: Bool;
    broken
vars == <<seat,head,tail,calls,bound,broken>>
Start(fault) == /\ seat = "Held" /\ head = "Waiting" /\ tail = "Absent"
                /\ calls = 0 /\ bound = TRUE /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Join == /\ tail = "Absent" /\ seat = "Held" /\ tail' = "Waiting"
        /\ UNCHANGED <<seat,head,calls,bound,broken>>
Replace == /\ head = "Waiting" /\ head' = "Replacing"
           /\ UNCHANGED <<seat,tail,calls,bound,broken>>
ObserverDrop == /\ head = "Replacing" /\ head' = "Delivering" /\ seat' = "A"
                /\ UNCHANGED <<tail,calls,bound,broken>>
Forward == /\ seat' = IF tail = "Waiting" THEN "B" ELSE "Free"
           /\ tail' = IF tail = "Waiting" THEN "Notified" ELSE tail
Panic == /\ head = "Delivering" /\ head' = "Refunded" /\ calls' = calls + 1
         /\ Forward /\ bound' = FALSE /\ UNCHANGED broken
Delivered == /\ head = "Delivering" /\ head' = "Claimed" /\ calls' = calls + 1
             /\ bound' = FALSE /\ UNCHANGED <<seat,tail,broken>>
\* e59697ab: the inner Pending decision predates the last observer drop.
Recheck == /\ head = "Refunded"
           /\ head' = IF ~broken /\ seat = "Free" THEN "Claimed" ELSE "Rearmed"
           /\ bound' = (~broken /\ seat # "Free")
           /\ seat' = IF ~broken /\ seat = "Free" THEN "A" ELSE seat
           /\ UNCHANGED <<tail,calls,broken>>
CancelB == /\ tail = "Waiting" /\ tail' = "Cancelled"
           /\ UNCHANGED <<seat,head,calls,bound,broken>>
\* Dropping the selected successor or polling it and returning its seat.
ReturnB == /\ seat = "B" /\ tail' = "Done"
           /\ seat' = IF head = "Rearmed" /\ bound THEN "A" ELSE "Free"
           /\ calls' = IF head = "Rearmed" /\ bound THEN calls + 1 ELSE calls
           /\ head' = IF head = "Rearmed" /\ bound THEN "Notified" ELSE head
           /\ UNCHANGED <<bound,broken>>
PollA == /\ head = "Notified" /\ head' = "Claimed"
         /\ bound' = FALSE /\ UNCHANGED <<seat,tail,calls,broken>>
CancelA == /\ head \in {"Rearmed", "Notified", "Waiting"} /\ head' = "Cancelled"
           /\ IF seat = "B" THEN UNCHANGED <<seat,tail>> ELSE Forward
           /\ bound' = FALSE /\ UNCHANGED <<calls,broken>>
Release == /\ head = "Claimed" /\ head' = "Done" /\ Forward
           /\ UNCHANGED <<calls,bound,broken>>
Next == Join \/ Replace \/ ObserverDrop \/ Panic \/ Delivered \/ Recheck \/ CancelB
        \/ ReturnB \/ PollA \/ CancelA \/ Release
Safe == /\ (seat = "A" <=> head \in {"Delivering", "Claimed", "Notified"})
        /\ (seat = "B" <=> tail = "Notified")
        /\ (head = "Rearmed" => bound /\ seat = "B") /\ calls <= 2
        /\ (seat = "Free" => tail # "Waiting")
\* Calls eventually return or unwind; live holders poll after notice and release.
Spec == Init /\ [][Next]_vars /\ WF_vars(Replace) /\ WF_vars(ObserverDrop)
        /\ WF_vars(Panic \/ Delivered) /\ WF_vars(Recheck) /\ WF_vars(ReturnB)
        /\ WF_vars(PollA) /\ WF_vars(Release)
Progress == /\ <>(head \in {"Done", "Cancelled"} /\ seat = "Free")
            /\ (tail = "Waiting" ~> tail \in {"Done", "Cancelled"})
=============================================================================
