---------------------------- MODULE Handoff -----------------------------
EXTENDS Naturals
\* A has an outer scope place. B and C can hold two inner places while
\* waiting on the same runtime seat. No scope inherits another's limit.
VARIABLES
    \* @type: Str;
    seat,
    \* @type: Str;
    head,
    \* @type: Str;
    tail,
    \* @type: Str;
    third,
    \* @type: Int;
    inner,
    \* @type: Bool;
    bound,
    \* @type: Int;
    calls,
    \* @type: Bool;
    broken
vars == <<seat,head,tail,third,inner,bound,calls,broken>>
Start(fault) == /\ seat = "Held" /\ head = "Waiting" /\ tail = "Absent" /\ third = "Absent"
                /\ inner = 0 /\ calls = 0 /\ bound = TRUE /\ broken = fault
Init == Start(FALSE)
Defect == Start(TRUE)
Join == /\ tail = "Absent" /\ seat = "Held" /\ tail' = "Waiting" /\ inner' = inner + 1
        /\ UNCHANGED <<seat,head,third,calls,bound,broken>>
Nest == /\ tail = "Waiting" /\ third = "Absent" /\ third' = "Waiting" /\ inner' = inner + 1
        /\ UNCHANGED <<seat,head,tail,calls,bound,broken>>
Replace == /\ head = "Waiting" /\ head' = "Replacing"
           /\ UNCHANGED <<seat,tail,third,inner,calls,bound,broken>>
ObserverDrop == /\ head = "Replacing" /\ head' = "Delivering" /\ seat' = "A"
                /\ UNCHANGED <<tail,third,inner,calls,bound,broken>>
\* B then C, then a fresh number for A after refund. Notification and
\* consumption are separate: the recipient can disappear at either boundary.
NextSeat(b,c) == IF b = "Waiting" THEN "B" ELSE IF c = "Waiting" THEN "C" ELSE "Free"
Forward == /\ seat' = NextSeat(tail,third)
           /\ tail' = IF seat' = "B" THEN "Notified" ELSE tail
           /\ third' = IF seat' = "C" THEN "Notified" ELSE third
           /\ UNCHANGED <<inner,broken>>
Panic == /\ head = "Delivering" /\ head' = "Refunded" /\ calls' = calls + 1
         /\ Forward /\ bound' = FALSE
Delivered == /\ head = "Delivering" /\ head' = "Claimed" /\ calls' = calls + 1
             /\ bound' = FALSE /\ UNCHANGED <<seat,tail,third,inner,broken>>
Recheck == /\ head = "Refunded"
           /\ head' = IF ~broken /\ seat = "Free" THEN "Claimed" ELSE "Rearmed"
           /\ bound' = (~broken /\ seat # "Free")
           /\ seat' = IF ~broken /\ seat = "Free" THEN "A" ELSE seat
           /\ UNCHANGED <<tail,third,inner,calls,broken>>
CancelB == /\ tail = "Waiting" /\ tail' = "Cancelled" /\ inner' = inner - 1
           /\ UNCHANGED <<seat,head,third,calls,bound,broken>>
CancelC == /\ third = "Waiting" /\ third' = "Cancelled" /\ inner' = inner - 1
           /\ UNCHANGED <<seat,head,tail,calls,bound,broken>>
GiveBack == /\ inner' = inner - 1
            /\ seat' = IF head = "Rearmed" /\ bound THEN "A" ELSE "Free"
            /\ calls' = IF seat' = "A" THEN calls + 1 ELSE calls
            /\ head' = IF seat' = "A" THEN "Notified" ELSE head
            /\ UNCHANGED <<bound,broken>>
LeaveB(outcome) == /\ tail' = outcome
                   /\ IF third = "Waiting" THEN
                         /\ seat' = "C" /\ third' = "Notified" /\ inner' = inner - 1
                         /\ UNCHANGED <<head,calls,bound,broken>>
                      ELSE GiveBack /\ UNCHANGED third
ReturnB == seat = "B" /\ LeaveB("Done")
PanicB == seat = "B" /\ LeaveB("Unwound")
LeaveC(outcome) == /\ third' = outcome /\ GiveBack /\ UNCHANGED tail
ReturnC == seat = "C" /\ LeaveC("Done")
PanicC == seat = "C" /\ LeaveC("Unwound")
PollA == /\ head = "Notified" /\ head' = "Claimed"
         /\ bound' = FALSE /\ UNCHANGED <<seat,tail,third,inner,calls,broken>>
\* Cancellation at a poll-internal cut means unwind and destruction, not
\* concurrent drop of a borrowed future. A stale delivery cannot refund twice.
CancelA == /\ head \notin {"Done","Cancelled"} /\ head' = "Cancelled"
           /\ IF seat \in {"B","C"} THEN UNCHANGED <<seat,tail,third,inner,broken>> ELSE Forward
           /\ bound' = FALSE /\ UNCHANGED calls
Release == /\ head = "Claimed" /\ head' = "Done" /\ Forward /\ UNCHANGED <<calls,bound>>
Next == Join \/ Nest \/ Replace \/ ObserverDrop \/ Panic \/ Delivered \/ Recheck \/ CancelB \/ CancelC
        \/ ReturnB \/ PanicB \/ ReturnC \/ PanicC \/ PollA \/ CancelA \/ Release
Held(x) == IF x \in {"Waiting","Notified"} THEN 1 ELSE 0
Safe == /\ (seat = "A" <=> head \in {"Delivering", "Claimed", "Notified"})
        /\ (seat = "B" <=> tail = "Notified") /\ (seat = "C" <=> third = "Notified")
        /\ (head = "Rearmed" => bound /\ seat \in {"B","C"}) /\ calls <= 2
        /\ inner = Held(tail) + Held(third) /\ inner \in 0..2
        /\ (seat = "Free" => inner = 0) /\ (seat = "C" => tail # "Waiting")
Spec == Init /\ [][Next]_vars /\ WF_vars(Replace) /\ WF_vars(ObserverDrop)
        /\ WF_vars(Panic \/ Delivered) /\ WF_vars(Recheck) /\ WF_vars(ReturnB \/ PanicB)
        /\ WF_vars(ReturnC \/ PanicC) /\ WF_vars(PollA) /\ WF_vars(Release)
Progress == /\ <>(head \in {"Done", "Cancelled"} /\ seat = "Free" /\ inner = 0)
            /\ (tail = "Waiting" ~> Held(tail) = 0) /\ (third = "Waiting" ~> Held(third) = 0)
=============================================================================
