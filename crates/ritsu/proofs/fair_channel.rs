// Open queue under its mutex. The source projection in fair-queue.py
// checks that both arrivals and retries use these counts and that a
// rejected selected ticket is restored before considering forwarding.
include!("retry.rs");
include!("../src/channel/drop_retry.rs");
include!("../src/primitives/grant_steps.rs");

// FairQueue::abandon has already removed the reservation. Check the
// shared ticket take and map withdrawal before using the channel-specific
// redispatch rule. Registration is checked separately in grant.rs.
macro_rules! fair_abandon {
    (fn subscribe<W>($($args:tt)*) $book:block
     fn abandon<W>($q:ident:&mut BTreeMap<u128,W>, $t:ident:&mut Option<u128>) -> (Option<W>, bool) $body:block) => {
        verus! {
            fn abandon_waiter<W>($q:&mut BTreeMap<u128,W>, $t:&mut Option<u128>) -> (out:(Option<W>,bool))
                requires btree_map_wf(old($q)),old($t).is_some(),
                ensures btree_map_wf(final($q)), final($t).is_none(),
                    ({
                        let id=old($t).unwrap();
                        &&& final($q)@==old($q)@.remove(id)
                        &&& if old($q)@.contains_key(id) {
                            out==(Some(old($q)@[id]),false)
                        } else {out==(None::<W>,true)}
                    }),
            $body
        }
    }
}
grant_steps!(fair_abandon);
include!("../src/sleeper_steps.rs");

macro_rules! fair_signal {
    (fn enroll($c:ident:&mut usize,$u:ident:usize,$x:ident:bool) -> bool $book:block
     fn resume($r:ident:&mut usize) $resume:block
     fn signal($n:ident:usize) -> bool $body:block) => {
        verus! {
            fn enroll($c:&mut usize,$u:usize,$x:bool)->(out:bool)
                requires $x || $u>0 || *old($c)<usize::MAX,
                ensures out==(!$x && $u==0),
                    *final($c)==*old($c)+(if out {1int} else {0int}),
            $book
            fn resume($r:&mut usize)
                requires *old($r)>0,
                ensures *final($r)+1==*old($r),
            $resume
            fn signal($n:usize)->(out:bool)
                ensures out==($n>0),
            $body
        }
    }
}
sleeper_steps!(fair_signal);

#[path = "../src/channel/fair/reservation.rs"]
mod reservation;
use reservation::{admits, unreserved};

verus! {
spec fn ahead(overdue:Set<u128>,ticket:u128)->Set<u128> {
    overdue.filter(|k:u128|k<ticket)
}

// Once a loser is overdue, any successful later consumer leaves
// enough units to cover that ticket and every earlier reservation.
proof fn protected(overdue:Set<u128>,key:u128,later:u128)
    requires overdue.contains(key),key<later,
    ensures ahead(overdue,key).len()<ahead(overdue,later).len(),
        ahead(overdue,key).len()<overdue.len(),
{
    let a=ahead(overdue,key);
    let b=ahead(overdue,later);
    assert(!a.contains(key));
    assert(a.insert(key).subset_of(b));
    assert(b.subset_of(overdue));
    vstd::set_lib::lemma_len_subset(a.insert(key),b);
    vstd::set_lib::lemma_len_subset(b,overdue);
}

fn later_turn(available:usize,reserved:usize,older:usize,registered:bool,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(key):Ghost<u128>,Ghost(later):Ghost<u128>)
    ->(take:bool)
    requires overdue.contains(key),key<later,reserved==overdue.len(),
        older==ahead(overdue,later).len(),
    ensures take ==> available>=ahead(overdue,key).len()+2,
{
    proof {protected(overdue,key,later);}
    if registered {admits(available,older)} else {unreserved(available,reserved)>0}
}

spec fn earlier(waiting:Set<u128>,id:u128)->bool {
    exists|k:u128| #[trigger] waiting.contains(k) && k<id
}

// The rejected retry transfers at most one other observer. Keep the
// observer paired with its key until after the mutex has been released.
fn restore_retry<W>(waiting:&mut BTreeMap<u128,W>,id:u128,waker:W,available:usize,
    Ghost(overdue):Ghost<Set<u128>>)->(out:(Option<(u128,W)>,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),!old(waiting)@.contains_key(id),
        available<=ahead(overdue,id).len(),
    ensures btree_map_wf(final(waiting)),out.1@==overdue.insert(id),
        final(waiting)@.contains_key(id) && final(waiting)@[id]==waker,
        out.0.is_some()==(available>0 && earlier(old(waiting)@.dom(),id)),
        match out.0 {
            Some((k,w))=>k<id && old(waiting)@.contains_key(k) && old(waiting)@[k]==w
                && final(waiting)@==old(waiting)@.insert(id,waker).remove(k)
                && forall|j:u128| #[trigger] old(waiting)@.contains_key(j) ==> k<=j,
            None=>final(waiting)@==old(waiting)@.insert(id,waker),
        },
{
    let ghost marked=overdue.insert(id);
    let replaced=waiting.insert(id,waker);
    assert(replaced.is_none());
    let choice=first(waiting);
    assert(waiting@.contains_key(id));
    assert(choice.is_some());
    let oldest=choice.unwrap();
    assert(waiting@.contains_key(oldest));
    assert((oldest<id)==earlier(old(waiting)@.dom(),id)) by {
        if earlier(old(waiting)@.dom(),id) {
            let j=choose|j:u128| #[trigger] old(waiting)@.dom().contains(j) && j<id;
            assert(waiting@.contains_key(j));
        } else if oldest<id {
            assert(old(waiting)@.contains_key(oldest));
            assert(old(waiting)@.dom().contains(oldest));
        }
    }
    let forward=if available>0 && reservation::earlier_waiter(choice,id) {
        let ghost prior=waiting@;
        let (k,w)=extract(waiting).unwrap();
        assert(prior.contains_key(oldest));
        assert(k<=oldest);
        assert forall|j:u128| #[trigger] old(waiting)@.contains_key(j) implies k<=j by {
            assert(prior.contains_key(j));
        }
        Some((k,w))
    } else {None};
    (forward,Ghost(marked))
}

// The last selected retry cannot go back to sleep with a usable unit.
// Every older overdue ticket is either waiting or independently selected.
proof fn forwarding_required(waiting:Set<u128>,selected:Set<u128>,overdue:Set<u128>,id:u128,
    available:usize)
    requires overdue.subset_of(waiting.union(selected)),selected.contains(id),
        !waiting.contains(id),0<available<=ahead(overdue,id).len(),
    ensures earlier(waiting,id) || earlier(selected,id),
{
    let older=ahead(overdue,id);
    assert(!older.is_empty());
    let k=choose|k:u128| #[trigger] older.contains(k);
    assert(overdue.contains(k));
    assert(waiting.contains(k) || selected.contains(k));
}

fn denied_cut<W>(waiting:&mut BTreeMap<u128,W>,id:u128,waker:W,available:usize,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(Option<(u128,W)>,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),!old(waiting)@.contains_key(id),
        selected.contains(id),overdue.subset_of(old(waiting)@.dom().union(selected)),
        available<=ahead(overdue,id).len(),
    ensures btree_map_wf(final(waiting)),out.1@==overdue.insert(id),
        final(waiting)@.contains_key(id) && final(waiting)@[id]==waker,
        available>0 ==> out.0.is_some() || earlier(selected.remove(id),id),
{
    let out=restore_retry(waiting,id,waker,available,Ghost(overdue));
    if available>0 && out.0.is_none() {
        proof {
            forwarding_required(old(waiting)@.dom(),selected,overdue,id,available);
            assert(earlier(selected,id));
            let j=choose|j:u128| #[trigger] selected.contains(j) && j<id;
            assert(selected.remove(id).contains(j));
        }
    }
    out
}

// A reader gets a distinct retry per available item, while writers
// pass one retry along while the queue still has space.
spec fn demand(writer:bool,available:nat)->nat {
    if writer && available>0 {1nat} else {available}
}

spec fn covers(waiting:Set<u128>,selected:Set<u128>,n:nat)->bool {
    forall|k:u128| #[trigger] waiting.contains(k) ==> n<=ahead(selected,k).len()
}

proof fn oldest_selected(waiting:Set<u128>,selected:Set<u128>,head:u128,
    writer:bool,available:nat)
    requires covers(waiting,selected,demand(writer,available)),available>0,
        waiting.contains(head) || selected.contains(head),
        forall|j:u128| #[trigger] selected.contains(j) ==> head<=j,
    ensures selected.contains(head),
{
    if waiting.contains(head) {
        assert(ahead(selected,head) =~= Set::empty());
    }
}

// A fresh subscriber has no younger reservations. A restored subscriber
// may have younger reservations but was denied by older ones alone.
proof fn join_waiting(waiting:Set<u128>,selected:Set<u128>,overdue:Set<u128>,id:u128,n:nat)
    requires covers(waiting,selected,n),overdue.subset_of(waiting.union(selected)),
        n<=ahead(overdue,id).len(),
    ensures covers(waiting.insert(id),selected,n),
{
    if earlier(waiting,id) {
        let k=choose|k:u128| #[trigger] waiting.contains(k) && k<id;
        assert(n<=ahead(selected,k).len());
        assert(ahead(selected,k).subset_of(ahead(selected,id)));
        vstd::set_lib::lemma_len_subset(ahead(selected,k),ahead(selected,id));
    } else {
        assert forall|j:u128| #[trigger] ahead(overdue,id).contains(j)
            implies ahead(selected,id).contains(j) by {
            assert(overdue.contains(j));
            assert(!waiting.contains(j));
        }
        assert(ahead(overdue,id).subset_of(ahead(selected,id)));
        vstd::set_lib::lemma_len_subset(ahead(overdue,id),ahead(selected,id));
    }
    assert(n<=ahead(selected,id).len());
    assert forall|k:u128| #[trigger] waiting.insert(id).contains(k)
        implies n<=ahead(selected,k).len() by {
        if k!=id {assert(waiting.contains(k));}
    }
}

// Consuming a unit or cancelling a selected observer removes at most
// one preceding retry. If the demand persists, pass it to the minimum.
proof fn debit(waiting:Set<u128>,selected:Set<u128>,id:u128,n:nat,m:nat)
    requires covers(waiting,selected,n),m+1<=n || m==0,
    ensures covers(waiting,selected.remove(id),m),
{
    assert forall|k:u128| #[trigger] waiting.contains(k)
        implies m<=ahead(selected.remove(id),k).len() by {
        let older=ahead(selected,k);
        assert(n<=older.len());
        assert(ahead(selected.remove(id),k) =~= older.remove(id));
        if older.contains(id) {assert(older.remove(id).len()+1==older.len());}
        else {assert(older.remove(id) =~= older);}
    }
}

proof fn credit(waiting:Set<u128>,selected:Set<u128>,first:u128,n:nat)
    requires covers(waiting,selected,n),waiting.contains(first),!selected.contains(first),
        forall|j:u128| #[trigger] waiting.contains(j) ==> first<=j,
    ensures covers(waiting.remove(first),selected.insert(first),n+1),
{
    assert forall|k:u128| #[trigger] waiting.remove(first).contains(k)
        implies n+1<=ahead(selected.insert(first),k).len() by {
        assert(waiting.contains(k));
        assert(first<k);
        let older=ahead(selected,k);
        assert(n<=older.len());
        assert(!older.contains(first));
        assert(ahead(selected.insert(first),k) =~= older.insert(first));
    }
}

fn covered_retry<W>(waiting:&mut BTreeMap<u128,W>,id:u128,waker:W,available:usize,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(selected):Ghost<Set<u128>>,Ghost(writer):Ghost<bool>)
    ->(out:(Option<(u128,W)>,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),!old(waiting)@.contains_key(id),selected.contains(id),
        forall|j:u128| #[trigger] old(waiting)@.dom().contains(j) ==> !selected.contains(j),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        available<=ahead(overdue,id).len(),
        covers(old(waiting)@.dom(),selected,demand(writer,available as nat)),
    ensures btree_map_wf(final(waiting)),out.1@==overdue.insert(id),
        final(waiting)@.contains_key(id) && final(waiting)@[id]==waker,
        out.0.is_some()==(available>0 && earlier(old(waiting)@.dom(),id)),
        match out.0 {
            Some((k,w))=>k<id && old(waiting)@.contains_key(k) && old(waiting)@[k]==w
                && final(waiting)@==old(waiting)@.insert(id,waker).remove(k)
                && forall|j:u128| #[trigger] old(waiting)@.contains_key(j) ==> k<=j,
            None=>final(waiting)@==old(waiting)@.insert(id,waker),
        },
        covers(final(waiting)@.dom(),match out.0 {
            None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
        },demand(writer,available as nat)),
{
    let out=restore_retry(waiting,id,waker,available,Ghost(overdue));
    proof {
        let before=old(waiting)@.dom();
        let after=waiting@.dom();
        let n=demand(writer,available as nat);
        let keys=before.insert(id);
        let rest=selected.remove(id);
        if out.0.is_some() {
            let k=out.0.unwrap().0;
            assert(before.contains(k));
            assert(!selected.contains(k));
            assert(n>0);
            join_waiting(before,selected,overdue,id,n);
            debit(keys,selected,id,n,(n-1) as nat);
            assert forall|j:u128| #[trigger] keys.contains(j) implies k<=j by {
                if j!=id {assert(old(waiting)@.contains_key(j));}
            }
            credit(keys,rest,k,(n-1) as nat);
            assert(after =~= keys.remove(k));
        } else if available>0 {
            assert(!earlier(before,id));
            assert forall|k:u128| #[trigger] after.contains(k)
                implies n<=ahead(rest,k).len() by {
                if k<id {assert(before.contains(k));}
                assert(id<=k);
                assert forall|j:u128| #[trigger] ahead(overdue,id).contains(j)
                    implies ahead(rest,k).contains(j) by {
                    assert(overdue.contains(j));
                    assert(!before.contains(j));
                }
                assert(ahead(overdue,id).subset_of(ahead(rest,k)));
                vstd::set_lib::lemma_len_subset(ahead(overdue,id),ahead(rest,k));
            }
        }
    }
    out
}

// Increasing supply, or reassigning a selected ticket's obligation,
// uses the executable minimum-key extraction. The empty case has no
// waiting tickets left to cover.
spec fn minimum_claim<W>(before:Map<u128,W>,after:Map<u128,W>,picked:Option<(u128,W)>)->bool {
    match picked {
        Some((k,w))=>before.contains_key(k) && before[k]==w && after==before.remove(k)
            && forall|j:u128| #[trigger] before.contains_key(j) ==> k<=j,
        None=>before.is_empty() && after==before,
    }
}

// Disabled transitions cannot silently consume a callback. On an
// enabled transition only an empty registration map can return none.
spec fn claim_if<W>(before:Map<u128,W>,after:Map<u128,W>,picked:Option<(u128,W)>,enabled:bool)->bool {
    if enabled {minimum_claim(before,after,picked)} else {after==before && picked.is_none()}
}

fn select_retry<W>(waiting:&mut BTreeMap<u128,W>,Ghost(selected):Ghost<Set<u128>>,
    Ghost(n):Ghost<nat>)->(out:Option<(u128,W)>)
    requires btree_map_wf(old(waiting)),forall|j:u128| #[trigger] old(waiting)@.dom().contains(j) ==> !selected.contains(j),
        covers(old(waiting)@.dom(),selected,n),
    ensures btree_map_wf(final(waiting)),
        minimum_claim(old(waiting)@,final(waiting)@,out),
        match out {
            Some((k,w))=>old(waiting)@.contains_key(k) && old(waiting)@[k]==w
                && final(waiting)@==old(waiting)@.remove(k)
                && covers(final(waiting)@.dom(),selected.insert(k),n+1),
            None=>final(waiting)@==old(waiting)@ && covers(final(waiting)@.dom(),selected,n+1),
        },
{
    let out=extract(waiting);
    proof {
        let keys=old(waiting)@.dom();
        if out.is_some() {
            let k=out.unwrap().0;
            assert(keys.contains(k));
            assert(!selected.contains(k));
            assert forall|j:u128| #[trigger] keys.contains(j) implies k<=j by {
                assert(old(waiting)@.contains_key(j));
            }
            credit(keys,selected,k,n);
            assert(waiting@.dom() =~= keys.remove(k));
        } else {
            assert(waiting@.dom() =~= Set::empty());
        }
    }
    out
}

// Supply selects on every reader increment and on the first free
// writer slot. A selected writer passes the retry while space remains.
proof fn counts(writer:bool,available:nat,cancel:bool)
    requires cancel || available>0,
    ensures demand(writer,available+1)==demand(writer,available)
            + (if !writer || available==0 {1nat} else {0nat}),
        ({
            let next=if cancel {available} else {(available-1) as nat};
            let pass=next>0 && (cancel || writer);
            let n=demand(writer,available);
            demand(writer,next)==(if n==0 {0nat} else {(n-1) as nat})
                + (if pass {1nat} else {0nat})
        }),
{
}

spec fn service_count(writer:bool,used:usize,limit:usize)->nat {
    demand(writer,if writer {(limit-used) as nat} else {used as nat})
}

spec fn picked(selected:Set<u128>,id:u128,next:Option<u128>)->Set<u128> {
    match next { Some(k)=>selected.remove(id).insert(k),None=>selected.remove(id) }
}

proof fn redirect(waiting:Set<u128>,selected:Set<u128>,id:u128,n:nat,k:u128)
    requires n>0,covers(waiting,selected,n),waiting.contains(k),!selected.contains(k),
        forall|j:u128| #[trigger] waiting.contains(j) ==> k<=j,
    ensures covers(waiting.remove(k),picked(selected,id,Some(k)),n),
{
    debit(waiting,selected,id,n,(n-1) as nat);
    credit(waiting,selected.remove(id),k,(n-1) as nat);
}

// A cancellation uses physical membership to decide on transfer. A
// removed waiting ticket cannot also have a retry to forward.
fn leave<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    ticket:&mut Option<u128>,Ghost(id):Ghost<u128>,Ghost(selected):Ghost<Set<u128>>)->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(waiting)),used<=limit,*old(ticket)==Some(id),
        forall|j:u128| #[trigger] old(waiting)@.dom().contains(j) ==> !selected.contains(j),
        old(waiting)@.contains_key(id) || selected.contains(id),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
    ensures btree_map_wf(final(waiting)),final(ticket).is_none(),!final(waiting)@.contains_key(id),
        out.0.is_some()==old(waiting)@.contains_key(id),
        selected.contains(id) && service_count(writer,used,limit)>0 ==>
            minimum_claim(old(waiting)@,final(waiting)@,out.1),
        claim_if(old(waiting)@.remove(id),final(waiting)@,out.1,
            selected.contains(id) && service_count(writer,used,limit)>0),
        out.0.is_some() ==> out.1.is_none() && out.0.unwrap()==old(waiting)@[id],
        match out.1 {
            Some((k,w))=>old(waiting)@.contains_key(k) && old(waiting)@[k]==w
                && final(waiting)@==old(waiting)@.remove(k)
                && covers(final(waiting)@.dom(),picked(selected,id,Some(k)),service_count(writer,used,limit)),
            None=>final(waiting)@==old(waiting)@.remove(id)
                && covers(final(waiting)@.dom(),selected.remove(id),service_count(writer,used,limit)),
        },
{
    proof { if !waiting@.contains_key(id) {assert(waiting@.remove(id) =~= waiting@);} }
    let (old_waker,wake)=cancel_retry!(
        abandon_waiter(waiting,ticket),
        retry_ready(writer,false,used,limit),
        extract(waiting)
    );
    proof {
        let keys=old(waiting)@.dom();
        let n=service_count(writer,used,limit);
        if wake.is_some() {
            let k=wake.unwrap().0;
            assert(keys.contains(k));
            assert(!selected.contains(k));
            assert forall|j:u128| #[trigger] keys.contains(j) implies k<=j by {
                assert(old(waiting)@.contains_key(j));
            }
            assert forall|j:u128| #[trigger] old(waiting)@.contains_key(j) implies k<=j by {
                assert(keys.contains(j));
            }
            redirect(keys,selected,id,n,k);
            assert(waiting@.dom() =~= keys.remove(k));
        } else if old_waker.is_some() {
            assert(keys.contains(id));
            assert(!selected.contains(id));
            assert(selected.remove(id) =~= selected);
            assert forall|j:u128| #[trigger] waiting@.dom().contains(j)
                implies n<=ahead(selected,j).len() by {assert(keys.contains(j));}
        } else if n>0 {
            assert(waiting@.dom() =~= Set::empty());
            assert(old(waiting)@.is_empty());
        }
        if selected.contains(id) && n>0 {
            assert(!keys.contains(id));
            assert(minimum_claim(old(waiting)@,waiting@,wake));
        }
    }
    (old_waker,wake)
}

// The BTreeSet removal happens first. Its resulting cardinality is
// the argument to the real blocking-reader readiness test.
fn cancel_live<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    ticket:&mut Option<u128>,reserved_after:usize,sleepers:usize,
    Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<W>,Option<(u128,W)>,bool,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),used<=limit,old(ticket).is_some(),
        forall|j:u128| #[trigger] old(waiting)@.dom().contains(j) ==> !selected.contains(j),
        old(waiting)@.dom().union(selected).contains(old(ticket).unwrap()),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
    ensures btree_map_wf(final(waiting)),final(ticket).is_none(),
        ({
            let id=old(ticket).unwrap();
            let live=old(waiting)@.dom().union(selected);
            let after=match out.1 {
                Some((k,_))=>selected.remove(id).insert(k),None=>selected.remove(id),
            };
            &&& out.0.is_some()==old(waiting)@.contains_key(id)
            &&& claim_if(old(waiting)@.remove(id),final(waiting)@,out.1,
                selected.contains(id) && service_count(writer,used,limit)>0)
            &&& selected.contains(id) && service_count(writer,used,limit)>0 ==>
                minimum_claim(old(waiting)@,final(waiting)@,out.1)
            &&& out.0.is_some() ==> out.0.unwrap()==old(waiting)@[id] && out.1.is_none()
            &&& out.1.is_some() ==> old(waiting)@.contains_key(out.1.unwrap().0)
                && out.1.unwrap().1==old(waiting)@[out.1.unwrap().0]
            &&& final(waiting)@.dom().union(after)==live.remove(id)
            &&& forall|j:u128| #[trigger] final(waiting)@.dom().contains(j) ==> !after.contains(j)
            &&& covers(final(waiting)@.dom(),after,service_count(writer,used,limit))
            &&& out.3@==overdue.remove(id) && out.3@.subset_of(live.remove(id))
            &&& out.2==(!writer && sleepers>0 && used>out.3@.len())
            &&& !writer && sleepers>0 && overdue.contains(id) && used==overdue.len() ==> out.2
        }),
{
    let ghost id=ticket.unwrap();
    let ghost rest=overdue.remove(id);
    let (retired,forward)=leave(waiting,writer,used,limit,ticket,Ghost(id),Ghost(selected));
    let sleeping=!writer && signal(sleepers) && unreserved(used,reserved_after)>0;
    proof {
        let live=old(waiting)@.dom().union(selected);
        if let Some((k,_))=forward {
            assert(retired.is_none());
            assert(k!=id);
            assert(waiting@.dom().union(selected.remove(id).insert(k)) =~= live.remove(id));
        } else {
            assert(waiting@.dom().union(selected.remove(id)) =~= live.remove(id));
        }
        assert(rest.subset_of(live.remove(id)));
        if overdue.contains(id) {assert(rest.len()+1==overdue.len());}
    }
    (retired,forward,sleeping,Ghost(rest))
}

// Two serializations of an enrollment and the cancellation that
// releases one reserved item. Other sleepers are retained. A wake
// prompts a recheck and never assigns ownership of a particular item.
fn wait_or_release<W>(waiting:&mut BTreeMap<u128,W>,used:usize,limit:usize,
    ticket:&mut Option<u128>,reserved_after:usize,sleepers:&mut usize,wait_first:bool,
    Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<W>,Option<(u128,W)>,bool))
    requires btree_map_wf(old(waiting)),used<=limit,old(ticket).is_some(),
        *old(sleepers)<usize::MAX,overdue.len()==used,overdue.contains(old(ticket).unwrap()),
        forall|j:u128| #[trigger] old(waiting)@.dom().contains(j) ==> !selected.contains(j),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
        covers(old(waiting)@.dom(),selected,service_count(false,used,limit)),
    ensures btree_map_wf(final(waiting)),final(ticket).is_none(),
        *final(sleepers)==*old(sleepers),out.2==(wait_first || *old(sleepers)>0),
        reserved_after<used,
{
    assert(overdue.remove(ticket.unwrap()).len()+1==overdue.len());
    if wait_first {
        let waiting_now=enroll(sleepers,unreserved(used,used),false);
        assert(waiting_now);
    }
    let (retired,forward,notify,_)=cancel_live(waiting,false,used,limit,ticket,reserved_after,
        *sleepers,Ghost(selected),Ghost(overdue));
    if wait_first {
        assert(notify);
        // Conditional on this reader returning from the condvar wait.
        resume(sleepers);
    }
    let again=enroll(sleepers,unreserved(used,reserved_after),false);
    assert(!again);
    (retired,forward,notify)
}

// Readers select on every increment. Writers begin one chain on becoming writable.
fn supply<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    Ghost(selected):Ghost<Set<u128>>)->(out:Option<(u128,W)>)
    requires btree_map_wf(old(waiting)),used<=limit,
        if writer {used>0} else {used<limit},
        forall|j:u128| #[trigger] old(waiting)@.dom().contains(j) ==> !selected.contains(j),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
    ensures btree_map_wf(final(waiting)),
        claim_if(old(waiting)@,final(waiting)@,out,!writer || used==limit),
        ({
            let required=service_count(writer,if writer {(used-1) as usize} else {(used+1) as usize},limit);
            match out {
                Some((k,w))=>old(waiting)@.contains_key(k) && old(waiting)@[k]==w
                    && final(waiting)@==old(waiting)@.remove(k)
                    && covers(final(waiting)@.dom(),selected.insert(k),required),
                None=>final(waiting)@==old(waiting)@
                    && covers(final(waiting)@.dom(),selected,required),
            }
        }),
{
    let ghost n=service_count(writer,used,limit);
    if !writer || start_writer(used,limit) {
        select_retry(waiting,Ghost(selected),Ghost(n))
    } else {None}
}

// Selected writers pass a turn while room remains after committing.
fn finish_turn<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    id:u128,Ghost(selected):Ghost<Set<u128>>)->(out:Option<(u128,W)>)
    requires btree_map_wf(old(waiting)),used<=limit,selected.contains(id),
        if writer {used<limit} else {used>0},
        forall|j:u128| #[trigger] old(waiting)@.dom().contains(j) ==> !selected.contains(j),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
    ensures btree_map_wf(final(waiting)),
        claim_if(old(waiting)@,final(waiting)@,out,writer && used+1<limit),
        ({
            let required=service_count(writer,if writer {(used+1) as usize} else {(used-1) as usize},limit);
            match out {
                Some((k,w))=>old(waiting)@.contains_key(k) && old(waiting)@[k]==w
                    && final(waiting)@==old(waiting)@.remove(k)
                    && covers(final(waiting)@.dom(),selected.remove(id).insert(k),required),
                None=>final(waiting)@==old(waiting)@
                    && covers(final(waiting)@.dom(),selected.remove(id),required),
            }
        }),
{
    let ghost n=service_count(writer,used,limit);
    let ghost rest=selected.remove(id);
    proof {debit(waiting@.dom(),selected,id,n,(n-1) as nat);}
    if writer && pass_writer(true,used+1,limit) {
        assert forall|j:u128| #[trigger] waiting@.dom().contains(j) implies !rest.contains(j) by {
            assert(!selected.contains(j));
        }
        select_retry(waiting,Ghost(rest),Ghost((n-1) as nat))
    } else {None}
}
}
