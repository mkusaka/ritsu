// The failed replacement has already refunded A's seat to B. Race the
// outer scope recheck against the successor's return, one message each.
event Recheck;
event ReturnSeat;

machine Observer {
    start state Send {
        entry (room: machine) { send room, Recheck; }
    }
}
machine Successor {
    start state Send {
        entry (room: machine) { send room, ReturnSeat; }
    }
}
machine Room {
    var broken: bool;
    var waiting: bool;
    var free: bool;
    var served: bool;
    var arrivals: int;
    start state Refund {
        entry (fault: bool) {
            broken = fault;
            new Observer(this);
            new Successor(this);
        }
        on Recheck do {
            // e59697ab: returning Pending without reclaiming or rearming.
            if (!broken) {
                if (free) { free = false; served = true; }
                else { waiting = true; }
            }
            checkSeat();
        }
        on ReturnSeat do {
            if (waiting) { waiting = false; served = true; }
            else { free = true; }
            checkSeat();
        }
    }
    fun checkSeat() {
        arrivals = arrivals + 1;
        if (arrivals == 2) {
            assert served && !free && !waiting, "refund stranded scope";
        }
    }
}
machine Fixed { start state Boot { entry { new Room(false); } } }
machine Old { start state Boot { entry { new Room(true); } } }
test CorrectOrder [main=Fixed]: {Fixed, Room, Observer, Successor};
test LostBinding [main=Old]: {Old, Room, Observer, Successor};
