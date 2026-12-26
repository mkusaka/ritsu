// Shared by SC ownership and weak-memory visibility histories.
verus! {
enum Phase { Free, Reserved, Initialized, Published, Claimed, Returned }

spec fn slot_step(a:Phase,b:Phase)->bool {
    match a {
        Phase::Free=>b==Phase::Reserved,
        Phase::Reserved=>b==Phase::Initialized,
        Phase::Initialized=>b==Phase::Published || b==Phase::Claimed,
        Phase::Published=>b==Phase::Claimed,
        Phase::Claimed=>b==Phase::Returned,
        Phase::Returned=>b==Phase::Free,
    }
}

spec fn resident(p:Phase)->bool {
    p==Phase::Initialized || p==Phase::Published || p==Phase::Claimed
}
}
