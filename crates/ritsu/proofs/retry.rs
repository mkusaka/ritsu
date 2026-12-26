// Import the actual B-tree mutation client and its generic contracts.
include!("wait_queue.rs");
include!("../src/retry_steps.rs");
include!("../src/writer_steps.rs");
macro_rules! check_retry {
    (fn retry_ready($w:ident: bool, $c:ident: bool, $n:ident: usize, $l:ident: usize) -> bool $ready:block
     fn transfer_retry($r:ident: bool, $a:ident: bool) -> bool $pass:block) => {
        verus! {
            fn retry_ready($w:bool, $c:bool, $n:usize, $l:usize) -> (ready:bool)
                ensures ready == ($c || if $w { $n < $l } else { $n > 0 }),
            $ready
            fn transfer_retry($r:bool, $a:bool) -> (send:bool)
                ensures send == (!$r && $a),
            $pass
        }
    }
}
retry_steps!(check_retry);
macro_rules! check_writer {
    (fn start_writer($n:ident: usize, $m:ident: usize) -> bool $begin:block
     fn pass_writer($w:ident: bool, $a:ident: usize, $b:ident: usize) -> bool $pass:block) => {
        verus! {
            fn start_writer($n:usize, $m:usize) -> (out:bool)
                ensures out == ($n == $m),
            $begin
            fn pass_writer($w:bool, $a:usize, $b:usize) -> (out:bool)
                ensures out == ($w && $a < $b),
            $pass
        }
    }
}
writer_steps!(check_writer);

verus! {
// An open bounded queue with free capacity and waiting senders has at
// least one outstanding retry. A selected sender stays outstanding until
// it either commits, cancels or observes a full queue under the lock.
spec fn covered<W>(used:usize, limit:usize, wait:Map<u128,W>, retries:nat) -> bool {
    used <= limit && (used < limit && wait != Map::<u128,W>::empty() ==> retries > 0)
}

fn remove_one<W>(q:&mut BTreeMap<u128,W>, used:usize, limit:usize,
                 Ghost(retries):Ghost<nat>) -> (wake:Option<(u128,W)>)
    requires btree_map_wf(old(q)), used>0, covered(used,limit,old(q)@,retries),
    ensures btree_map_wf(final(q)),
        covered((used-1) as usize,limit,final(q)@,
            retries + if wake.is_some() { 1nat } else { 0nat }),
{
    if start_writer(used,limit) { extract(q) } else { None }
}

// A newcomer may take a slot ahead of a selected sender. A waited
// commit can discharge one obligation, and wakes a successor if needed.
fn add_one<W>(q:&mut BTreeMap<u128,W>, used:usize, limit:usize, waited:bool,
              Ghost(retries):Ghost<nat>, Ghost(spent):Ghost<nat>) -> (wake:Option<(u128,W)>)
    requires btree_map_wf(old(q)), used<limit, covered(used,limit,old(q)@,retries),
        spent <= retries, spent <= 1, !waited ==> spent == 0,
    ensures btree_map_wf(final(q)),
        covered((used+1) as usize,limit,final(q)@,
            (retries - spent) as nat + if wake.is_some() { 1nat } else { 0nat }),
{
    if pass_writer(waited,used+1,limit) { extract(q) } else { None }
}

// A live writer ticket absent from the pending map owns a retry.
// Cancellation consumes this right and can pass it to the oldest peer.
fn cancel_writer<W>(q:&mut BTreeMap<u128,W>, used:usize, limit:usize, ticket:u128,
                    Ghost(retries):Ghost<nat>) -> (out:(Option<W>, Option<(u128,W)>))
    requires btree_map_wf(old(q)), covered(used,limit,old(q)@,retries),
        !old(q)@.contains_key(ticket) ==> retries > 0,
    ensures btree_map_wf(final(q)), !final(q)@.contains_key(ticket),
        out.0.is_some() == old(q)@.contains_key(ticket),
        out.0.is_some() ==> out.1.is_none(),
        covered(used,limit,final(q)@,
            (if out.0.is_none() { (retries-1) as nat } else { retries })
            + if out.1.is_some() { 1nat } else { 0nat }),
{
    let removed = withdraw(q,ticket);
    let ready = retry_ready(true,false,used,limit);
    let wake = if transfer_retry(removed.is_some(),ready) { extract(q) } else { None };
    (removed,wake)
}

fn register_writer<W>(q:&mut BTreeMap<u128,W>, next:&mut u128, value:W,
                      used:usize, limit:usize, Ghost(retries):Ghost<nat>)
    -> (out:Result<u128,W>)
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(next)), *old(next)<u128::MAX,
        covered(used,limit,old(q)@,retries),
    ensures btree_map_wf(final(q)), fresh(final(q)@,*final(next)),
        out.is_ok() == (used == limit),
        covered(used,limit,final(q)@,if out.is_ok() {0nat} else {retries}),
{
    if retry_ready(true,false,used,limit) {Err(value)}
    else {Ok(book(q,next,value))}
}
}

verus! {
// Readers have a stronger invariant. Every successful send selects one
// waiting reader, so while readers remain registered, each buffered item
// has at least one retry. A consuming newcomer may leave excess retries.
spec fn readable<W>(used:usize, wait:Map<u128,W>, retries:nat) -> bool {
    wait != Map::<u128,W>::empty() ==> retries >= used
}

fn register_reader<W>(q:&mut BTreeMap<u128,W>, next:&mut u128, value:W,
                      used:usize, limit:usize, Ghost(retries):Ghost<nat>)
    -> (out:Result<u128,W>)
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(next)), *old(next)<u128::MAX,
        readable(used,old(q)@,retries), used <= limit,
    ensures btree_map_wf(final(q)), fresh(final(q)@,*final(next)),
        out.is_ok() == (used == 0),
        readable(used,final(q)@,if out.is_ok() {0nat} else {retries}),
{
    if retry_ready(false,false,used,limit) {Err(value)}
    else {Ok(book(q,next,value))}
}

fn publish_to_reader<W>(q:&mut BTreeMap<u128,W>, used:usize, Ghost(retries):Ghost<nat>)
    -> (wake:Option<(u128,W)>)
    requires btree_map_wf(old(q)), used<usize::MAX, readable(used,old(q)@,retries),
    ensures btree_map_wf(final(q)),
        readable((used+1) as usize,final(q)@,
            retries + if wake.is_some() { 1nat } else { 0nat }),
{
    extract(q)
}

proof fn receive<W>(used:usize, wait:Map<u128,W>, retries:nat, spent:nat)
    requires used > 0, readable(used,wait,retries), spent <= retries, spent <= 1,
    ensures readable((used-1) as usize,wait,(retries-spent) as nat),
{}

fn cancel_reader<W>(q:&mut BTreeMap<u128,W>, used:usize, limit:usize, ticket:u128,
                    Ghost(retries):Ghost<nat>) -> (out:(Option<W>, Option<(u128,W)>))
    requires btree_map_wf(old(q)), readable(used,old(q)@,retries), used <= limit,
        !old(q)@.contains_key(ticket) ==> retries > 0,
    ensures btree_map_wf(final(q)), !final(q)@.contains_key(ticket),
        out.0.is_some() == old(q)@.contains_key(ticket),
        out.0.is_some() ==> out.1.is_none(),
        readable(used,final(q)@,
            (if out.0.is_none() { (retries-1) as nat } else { retries })
            + if out.1.is_some() { 1nat } else { 0nat }),
{
    let removed = withdraw(q,ticket);
    let ready = retry_ready(false,false,used,limit);
    let wake = if transfer_retry(removed.is_some(),ready) { extract(q) } else { None };
    (removed,wake)
}

proof fn initial<W>(limit:usize)
    ensures covered(0,limit,Map::<u128,W>::empty(),0), readable(0,Map::<u128,W>::empty(),0),
{}

fn seal_queue<W>(q:&mut BTreeMap<u128,W>, used:usize, limit:usize)
    -> (out:BTreeMap<u128,W>)
    requires btree_map_wf(old(q)), used <= limit,
    ensures btree_map_wf(final(q)), out@ == old(q)@,
        covered(used,limit,final(q)@,0), readable(used,final(q)@,0),
{
    let batch = detach(q);
    let reader = retry_ready(false,true,used,limit);
    let writer = retry_ready(true,true,used,limit);
    assert(reader && writer);
    batch
}
}
