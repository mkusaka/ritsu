"""Project Strong's production method bodies onto the SC permission model.

Each projected attempt has an exclusive atomic permission. A stale
count may enter a retry. iRC11 separately accounts for interference. No unsafe code is
compiled into the verifier. The two Box conversions and NonNull::as_ref
remain boundary operations, guarded here by exact source checks.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import os
import re
import runpy
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
HELPERS = runpy.run_path(str(HERE.parents[1] / "scripts/future-cuts.py"))
compact, body = HELPERS["compact"], HELPERS["body"]


def method(text, name):
    """Keep the original tokens, including keyword boundaries."""
    signature = f"fn {name}("
    clean = re.sub(r"//[^\n]*", "", text)
    expected = body(compact(clean), signature)
    start = clean.index("{", clean.index(signature)) + 1
    depth = 1
    for end in range(start, len(clean)):
        depth += (clean[end] == "{") - (clean[end] == "}")
        if depth == 0:
            result = clean[start:end].strip()
            if compact(result) == expected:
                return result
            break
    raise ValueError(f"review owner method {name} extraction")


def exact(text, name, wanted):
    actual = method(text, name)
    if compact(actual) != compact(wanted):
        raise ValueError(f"review Strong::{name} projection")
    return actual


def check_orders(native):
    """Pin the common order constants and the native and weak use sites."""
    files = ("src/strong_orders.rs", "src/strong_layout.rs", "irc11/strong_create.rs",
             "irc11/strong_drop.rs", "irc11/strong_detach.rs", "irc11/reclaim.rs",
             "irc11/strong_retry.rs")
    sources = [native] + [(HERE / path).read_text() for path in files]

    def unique(text, fragment):
        if compact(text).count(compact(fragment)) != 1:
            raise ValueError(f"review Strong ordering: {fragment}")

    def validate(rust, table, layout, create, release, detach, history, retry):
        unique(rust, 'include!("strong_orders.rs");')
        for client in (history, retry):
            unique(client, 'include!("../src/strong_orders.rs");')
        for name, ordering, operation in (
            ("RETAIN", "Relaxed", "retain_order"),
            ("RELEASE", "AcqRel", "release_order"),
            ("OBSERVE", "Relaxed", "observe_order"),
            ("COUNT_READ", "Acquire", "count_order"),
        ):
            unique(table, f"const {name}:Ordering=Ordering::{ordering};")
            unique(history, f"spec fn {operation}()->Ordering {{{name}}}")
        unique(create, "header.owners.load(OBSERVE,Tracked(vs),Tracked(&s.count))")
        unique(release, "release_owner!(wrap_owner(p),p,")
        unique(detach, "owner_count!(wrap_owner(p),")
        unique(retry, "let (actual,Tracked(acq),Ghost(ld))=counter.load(OBSERVE,")
        for operation in (
            "struct Allocation<T> { owners: AtomicUsize, value: T, }",
            "release_owner!(@debit owner.allocation($($loan),*).owners,1,RELEASE,[$($permission),*])",
            "$counter.fetch_sub($n,$order)",
            "$counter.fetch_sub_wrapping($n,$order,$view,$rel,$count)",
            "owner_cas!(@apply $owners,$previous,next,RETAIN,$permissions)",
            "owner_cas!(@apply $owners,$previous,$next,RELEASE,$permissions)",
            "$owners.compare_exchange($previous,$next,$order,OBSERVE $(,$arg)*)",
            "$counter.load(COUNT_READ $(,$arg)*)",
        ):
            unique(layout, operation)

    validate(*sources)
    for index, old, new in (
        (0, 'include!("strong_orders.rs");', ""),
        (1, "AcqRel", "Release"),
        (2, "$order, OBSERVE", "$order, RETAIN"),
        (2, "owners: AtomicUsize,", "owners: AtomicU32,"),
        (3, "header.owners.load(OBSERVE", "header.owners.load(COUNT_READ"),
        (4, "release_owner!(wrap_owner", "skip!(wrap_owner"),
        (5, "owner_count!(wrap_owner", "skip!(wrap_owner"),
        (6, "{COUNT_READ}", "{OBSERVE}"),
        (7, "counter.load(OBSERVE", "counter.load(COUNT_READ"),
    ):
        changed = sources.copy()
        changed[index] = changed[index].replace(old, new, 1)
        try:
            validate(*changed)
        except ValueError:
            continue
        raise ValueError(f"Strong order mutation survived: {old}")


def project(text):
    source = compact(text)
    for bound in ("Send", "Sync"):
        declaration = f"unsafe impl<T: Send + Sync> {bound} for Strong<T> {{}}"
        if compact(declaration) not in source:
            raise ValueError(f"review Strong {bound} bounds")
    if source.count("pubstructStrong<T>{ptr:NonNull<Allocation<T>>,ownership:PhantomData<Box<Allocation<T>>>,}") != 1:
        raise ValueError("review the owning handle representation")
    create = exact(text, "new", """
        let allocation = Box::new(owner_init!(value, []));
        Self {
            ptr: owner_pointer!(new Box::into_raw(allocation)),
            ownership: PhantomData,
        }
    """)
    # first supplies the raw allocation, initial count and split
    # permission. Project the actual field constructor after that cut.
    create = (create.split(";", 1)[1].strip()
              .replace("Box::into_raw(allocation)", "allocation")
              .replace("PhantomData", "credit"))
    if "Box::" in create or "owner_pointer!(new allocation)" not in create:
        raise ValueError("review initial Strong receipt")
    destructor = exact(text, "drop", """
        release_owner!(self, raw, unsafe { drop(Box::from_raw(raw)) },);
    """)
    debit = exact(text, "release_if_shared", """
        let owners = &self.allocation().owners;
        let previous = owners.load(OBSERVE);
        release_handle!(
            self, previous, next,
            owner_cas!(release owners, previous, next, []),
            spent => std::mem::forget(spent),
        )
    """)
    exact(text, "allocation", "unsafe { self.ptr.as_ref() }")
    pointer = exact(text, "as_ptr", "owner_pointer!(raw self.ptr)")
    deref = exact(text, "deref", "owner_value!(self, [])")
    count = exact(text, "strong_count", "owner_count!(self, [], [])")
    clone = exact(text, "clone", """
        let count = &self.allocation().owners;
        let mut previous = count.load(OBSERVE);
        loop {
            clone_attempt!(
                count, previous, [], reply => reply,
                panic!("strong count exhausted"),
                continue,
                return cloned_owner!(Self, self, PhantomData),
            );
        }
    """)
    # Make native exhaustion and retries distinct exits. Continue carries
    # the word supplied by refresh_word! to the next iteration.
    setup, iteration = clone.split("loop", 1)
    setup = setup.strip().replace("OBSERVE", "Tracked(&s.count)")
    attempt = iteration.strip()[1:-1].strip().replace("[]", "[permission]")
    attempt = attempt.replace('panic!("strong count exhausted")', "return Ok(None)")
    attempt = attempt.replace("continue", "return Err(previous)")
    mint = re.search(r"return\s+(cloned_owner!\([^)]+\))", attempt)
    if not mint:
        raise ValueError("review minted owner")
    attempt = attempt[:mint.start()] + "()" + attempt[mint.end():]
    handle = mint[1].replace("PhantomData", "credit")
    count = re.sub(r"\[\]\s*\)$", "[sc permission])", count)
    # Preserve the pointer variable from the call to Box::from_raw.
    # Project the finalizer onto physical deallocation and a callback.
    raw = re.search(r"Box::from_raw\((\w+)\)", compact(destructor))[1]
    destructor = compact(destructor).split("unsafe", 1)[0].replace("(self,", "(&self,") + """
        [],[verus_exec_expr!(Tracked(&mut current.count))],
        previous=>verus_exec_expr!({
            let Tracked(credit)=self.ownership;
            proof {current.credit.combine(credit);}
            previous
        }),
        verus_exec_expr!({
            assert(current.credit.frac()==1 as real);
            let tracked (body,_)=current.credit.take_resource();
            let tracked receipt=Physical{body,count:current.count,free:current.free};
            Ok(finalize_raw(RAW_HANDLE,Tracked(receipt),finish))
        }),verus_exec_expr!(Err(Tracked(current))))
    """.replace("RAW_HANDLE", raw)
    # Keep the loaded word as a parameter so it may have become stale
    # before the CAS. Model forgetting the spent handle by combining its
    # unique credit with the remaining pool.
    debit = re.sub(r"let previous\s*=\s*owners.load\(OBSERVE\);", "let permission=Tracked(&mut s.count);", debit)
    debit = debit.replace("[]", "[permission]").replace("std::mem::forget(spent)", """verus_exec_expr!({
                let Tracked(credit)=spent.ownership;
                proof {s.credit.combine(credit);}
                assert(s.count.value()+1==old(s).count.value());
                assert(s.credit.frac()==old(s).credit.frac()+unit());
                assert((s.count.value() as real)*unit()+unit()==(old(s).count.value() as real)*unit());
                assert(s.credit.resource()==old(s).credit.resource());
                assert(linked(p,s));
            })""")
    return (TEMPLATE.replace("CREATE_SOURCE", create).replace("DEBIT_SOURCE", debit).replace("FINAL_SOURCE", destructor).replace("POINTER_BODY", pointer).replace("DEREF_BODY", deref)
            .replace("COUNT_BODY", count).replace("CLONE_LOAD", setup)
            .replace("CLONE_COUNT", setup.split(";", 1)[0] + ";")
            .replace("CLONE_CAS", attempt).replace("CLONE_HANDLE", handle))

def locked_projection(text):
    text = text.split("#[cfg(test)]", 1)[0]
    constructor = exact(text, "new", """
        let owner = Strong::new(value);
        let anchor = anchor_start!(owner.clone(), entry, Mutex::new(entry), cell, Strong::new(cell),);
        Self { owner: Some(owner), anchor, }
    """)
    downgrade = exact(text, "downgrade", "Weak { anchor: self.anchor.clone(), }")
    borrow = exact(text, "deref", 'self.owner.as_deref().expect("active owner")')
    borrow = compact(borrow).replace('.as_deref().expect("activeowner")',
                                      '.as_ref().unwrap().deref()')
    if compact(text).count("pubstructStrongWithWeak<T>{owner:Option<Strong<T>>,anchor:Anchor<T>,}") != 1:
        raise ValueError("review active owner fields")
    active, weak = text.split("impl<T> Clone for Weak<T>", 1)
    exact(active, "clone", "self.clone_with(Strong::clone)")
    copy = exact(weak, "clone", "Self { anchor: self.anchor.clone(), }")
    # Both public constructors move precisely the newly minted anchor
    # credit. Keep the actual field initializer in each projection.
    downgrade = downgrade.replace("Weak {", "ObserverCopy {").replace(
        "self.anchor.clone()", "anchor.clone_once(Tracked(&mut roots)).unwrap()")
    copy = copy.replace("Self {", "ObserverCopy {").replace(
        "self.anchor.clone()", "candidate.unwrap()")
    if any("self." in cut or "ObserverCopy {" not in cut for cut in (downgrade, copy)):
        raise ValueError("review weak observer projection")
    destructor = exact(text, "drop", """
        let owner = self.owner.take().expect("active owner");
        release_or_lock!(
            owner.release_if_shared(),
            (),
            active => release_locked(&self.anchor, active, Strong::strong_count),
        )
    """)
    exact(text, "upgrade", "self.upgrade_with(Strong::clone)")
    upgrade = exact(text, "upgrade_with", """
        let slot = self.anchor.lock().unwrap_or_else(|poison| poison.into_inner());
        let (anchor, owner) = upgrade_pair!(slot, payload, self.anchor.clone(), retain(payload))?;
        Some(StrongWithWeak { owner: Some(owner), anchor, })
    """)
    direct = exact(text, "clone_with", """
        let (anchor, owner) = upgrade_pair!(self.owner, payload, self.anchor.clone(), retain(payload))
            .expect("active owner");
        Self { anchor, owner: Some(owner), }
    """)
    # Keep the production order, replacing the lock by an exclusive slot
    # borrow and returning the detached credit to the finalizer.
    locked = exact(text, "release_locked<T>", """
        let mut slot = anchor.lock().unwrap_or_else(|poison| poison.into_inner());
        drop(owner);
        detach_then_unlock!(
            observe(slot.as_ref().expect("active anchor")),
            &mut slot,
            drop(slot),
            last => drop(last),
        );
    """)
    init = compact(constructor).split("letanchor=", 1)[1].split(";", 1)[0]
    init = (init.replace("owner.clone()", "verus_exec_expr!(owner.clone_once(Tracked(&mut owners)).unwrap())")
            .replace("Mutex::new(entry)", "PCell::new(entry)")
            .replace("Strong::new(cell)", "(Counted::start(cell.0),cell.1)"))
    pair = compact(upgrade).split("=", 2)[2].split("?", 1)[0]
    # The direct path borrows the active owner's Option instead of the
    # protected Option. Both paths must retain exactly the same pair.
    active_pair = compact(direct).split("=", 1)[1].split(".expect(", 1)[0]
    if active_pair.replace("self.owner,", "slot,") != pair:
        raise ValueError("review active and weak pair order")
    pair = (pair.replace("self.anchor.clone()",
                         """verus_exec_expr!({
                             match clone_or_resume(weak,root_seen,Tracked(&mut current)) {
                                 Some(anchor)=>anchor,
                                 None=>return (Tracked(current),Upgrade::AnchorFull),
                             }
                         })""")
            .replace("retain(payload)",
                     "verus_exec_expr!(clone_or_resume(payload,body_seen,Tracked(&mut *owners)))"))
    release = compact(locked).split(";", 1)[1]
    take = destructor.split(";", 1)[0].replace('.expect("active owner")', '.unwrap()')
    start = compact(constructor).split(";", 2)[2].replace("Self{", "ActiveCopy{")
    admitted = compact(upgrade).split("?;", 1)[1].replace("StrongWithWeak{", "ActiveCopy{")
    cloned = compact(direct).split(";", 1)[1].replace("Self{", "ActiveCopy{")
    if cloned != "ActiveCopy{anchor,owner:Some(owner),}":
        raise ValueError("review active clone receipt")
    if admitted != "Some(" + start + ")" or "let owner =" not in take:
        raise ValueError("review active owner construction and withdrawal")
    dispatch = compact(destructor).split(";", 1)[1]
    dispatch = (dispatch.replace("owner.release_if_shared()", "probe")
                .replace(",(),", ",verus_exec_expr!((None,Tracked(current))),")
                .replace("release_locked(&self.anchor,active,Strong::strong_count)",
                         "verus_exec_expr!(release_locked(slot,p,active,Tracked(current)))"))
    return init, pair, dispatch, downgrade, copy, start, admitted, cloned, borrow, take, (release.replace("drop(owner);", "let Tracked(rest)=owner.release(Tracked(pool),|_:T| ()).unwrap_err();")
            .replace("detach_then_unlock!(", "let detached=detach_then_unlock!(")
            .replace('observe(slot.as_ref().expect("activeanchor"))',
                     "verus_exec_expr!(slot.as_ref().unwrap().strong_count(Tracked(&rest)))")
            .replace("&mutslot,", "slot,")
            .replace("drop(slot),", "verus_exec_expr!({proof {unlocked=true;}}),")
            .replace("last=>drop(last)", "last=>verus_exec_expr!({assert(unlocked);last})"))


TEMPLATE = r"""
include!("weak_raw.rs");
verus! {
impl<T> Counted<T> {
    fn start(value:T)->(out:(Self,Tracked<Pool<T>>))
        requires size_of::<Allocation<T>>()>0,
        ensures linked(out.0.ptr.as_ptr(),&out.1@),owns(&out.1@,&out.0.ownership@),
            out.1@.credit.resource().value().value==value,out.1@.count.value()==1,
    {
        let (allocation,pool,credit)=first(value);
        let owner=CREATE_SOURCE;
        (owner,pool)
    }

    fn as_ptr(&self)->(out:*mut Allocation<T>)
        ensures out==self.ptr.as_ptr(),
    { POINTER_BODY }

    fn allocation(&self)->(out:&Allocation<T>)
        requires self.ownership@.resource().ptr()==self.ptr.as_ptr(),
            self.ownership@.resource().is_init(),
        ensures *out==self.ownership@.resource().value(),
    {
        ptr_ref(self.as_ptr() as *const Allocation<T>,Tracked(self.ownership.borrow().borrow()))
    }

    fn deref(&self)->(out:&T)
        requires self.ownership@.resource().ptr()==self.ptr.as_ptr(),
            self.ownership@.resource().is_init(),
        ensures *out==self.ownership@.resource().value().value,
    { DEREF_BODY }

    fn strong_count(&self,Tracked(s):Tracked<&Pool<T>>)->(out:usize)
        requires linked(self.ptr.as_ptr(),s),owns(s,&self.ownership@),
        ensures out==s.count.value(),
    {
        proof {self.ownership.borrow().agree(&s.credit);}
        let permission=Tracked(&s.count);
        COUNT_BODY
    }

    fn release<R,F:FnOnce(T)->R>(self,Tracked(s):Tracked<Pool<T>>,finish:F)
        ->(out:Result<R,Tracked<Pool<T>>>)
        requires linked(self.ptr.as_ptr(),&s),owns(&s,&self.ownership@),
            finish.requires((s.credit.resource().value().value,)),
        ensures match out {
            Ok(v)=>s.count.value()==1 && finish.ensures((s.credit.resource().value().value,),v),
            Err(rest)=>linked(self.ptr.as_ptr(),&rest@) && rest@.credit.id()==s.credit.id()
                && rest@.credit.resource()==s.credit.resource() && rest@.free==s.free
                && rest@.count.value()+1==s.count.value(),
        },
    {
        let tracked mut current=s;
        proof {self.ownership.borrow().agree(&current.credit);}
        FINAL_SOURCE
    }

    fn release_if_shared(self,p:*mut Allocation<T>,previous:usize,Tracked(s):Tracked<&mut Pool<T>>)
        ->(out:Result<(),Self>)
        requires linked(p,old(s)),owns(old(s),&self.ownership@),self.ptr.as_ptr()==p,
        ensures linked(p,final(s)),final(s).credit.id()==old(s).credit.id(),
            final(s).credit.resource()==old(s).credit.resource(),final(s).free==old(s).free,
            out.is_ok()==(previous==old(s).count.value() && previous>2),
            match out {
                Ok(())=>final(s).count.value()+1==old(s).count.value() && final(s).count.value()>=2,
                Err(original)=>original==self && final(s).count.value()==old(s).count.value(),
            },
    {
        proof {self.ownership.borrow().agree(&s.credit);}
        DEBIT_SOURCE
    }

    fn clone_once(&self,Tracked(s):Tracked<&mut Pool<T>>)->(out:Option<Counted<T>>)
        requires linked(self.ptr.as_ptr(),old(s)),owns(old(s),&self.ownership@),
        ensures linked(self.ptr.as_ptr(),final(s)),owns(final(s),&self.ownership@),
            final(s).credit.resource()==old(s).credit.resource(),final(s).free==old(s).free,
            match out {
                None=>old(s).count.value()==usize::MAX && final(s).count.value()==old(s).count.value(),
                Some(new)=>new.ptr.as_ptr()==self.ptr.as_ptr() && owns(final(s),&new.ownership@)
                    && final(s).count.value()==old(s).count.value()+1,
            },
    {
        proof {self.ownership.borrow().agree(&s.credit);}
        CLONE_LOAD
        let (answer,Ghost(attempts))=self.clone_until_quiet(previous,Tracked(&mut *s));
        assert(attempts==1);
        answer
    }

    fn clone_observed(&self,seen:usize,Tracked(s):Tracked<&mut Pool<T>>)
        ->(out:Result<Option<Counted<T>>,usize>)
        requires linked(self.ptr.as_ptr(),old(s)),owns(old(s),&self.ownership@),
        ensures linked(self.ptr.as_ptr(),final(s)),owns(final(s),&self.ownership@),
            final(s).credit.resource()==old(s).credit.resource(),final(s).free==old(s).free,
            match out {
                Err(current)=>current==old(s).count.value() && current!=seen && seen>0
                    && seen<usize::MAX && final(s).count.value()==current,
                Ok(None)=>(seen==usize::MAX || seen==0) && final(s).count.value()==old(s).count.value(),
                Ok(Some(new))=>seen==old(s).count.value() && new.ptr.as_ptr()==self.ptr.as_ptr()
                    && owns(final(s),&new.ownership@) && final(s).count.value()==old(s).count.value()+1,
            },
    {
        proof {self.ownership.borrow().agree(&s.credit);}
        CLONE_COUNT
        let mut previous=seen;
        let permission=Tracked(&mut s.count);
        CLONE_CAS
        assert(previous==seen);
        assert(seen<18446744073709551615);
        let tracked fresh=s.credit.split_to(unit());
        let credit:Tracked<Share<T>>=Tracked(fresh);
        Ok(Some(CLONE_HANDLE))
    }

    // Interference stops after the initial observation. A stale candidate
    // loses once. Its returned word must drive the next native attempt.
    fn clone_until_quiet(&self,seen:usize,Tracked(s):Tracked<&mut Pool<T>>)
        ->(out:(Option<Counted<T>>,Ghost<nat>))
        requires linked(self.ptr.as_ptr(),old(s)),owns(old(s),&self.ownership@),
        ensures linked(self.ptr.as_ptr(),final(s)),owns(final(s),&self.ownership@),
            final(s).credit.resource()==old(s).credit.resource(),final(s).free==old(s).free,
            out.1@==(if 0<seen<usize::MAX && seen!=old(s).count.value() {2nat} else {1nat}),
            match out.0 {
                None=>(seen==usize::MAX || seen==0 || old(s).count.value()==usize::MAX)
                    && final(s).count.value()==old(s).count.value(),
                Some(new)=>0<seen<usize::MAX && new.ptr.as_ptr()==self.ptr.as_ptr()
                    && owns(final(s),&new.ownership@) && final(s).count.value()==old(s).count.value()+1,
            },
    {
        let mut candidate=seen;
        let ghost mut misses=0nat;
        loop
            invariant linked(self.ptr.as_ptr(),s),owns(s,&self.ownership@),
                s.credit.resource()==old(s).credit.resource(),s.free==old(s).free,
                s.count.value()==old(s).count.value(),
                (candidate==seen && misses==0) ||
                    (0<seen<usize::MAX && candidate==old(s).count.value() && candidate!=seen && misses==1),
            decreases if candidate==old(s).count.value() {0nat} else {1nat},
        {
            match self.clone_observed(candidate,Tracked(&mut *s)) {
                Ok(answer)=>return (answer,Ghost(misses+1)),
                Err(current)=>{candidate=current;proof {misses=misses+1;}},
            }
        }
    }
}
fn release_locked<T>(slot:&mut Option<Counted<T>>,p:*mut Allocation<T>,owner:Counted<T>,
    Tracked(pool):Tracked<Pool<T>>)->(out:(Option<Counted<T>>,Tracked<Pool<T>>))
    requires linked(p,&pool),pool.count.value()>1,owner.ptr.as_ptr()==p,
        owns(&pool,&owner.ownership@),old(slot).is_some(),
        old(slot).unwrap().ptr.as_ptr()==p,owns(&pool,&old(slot).unwrap().ownership@),
    ensures linked(p,&out.1@),out.1@.count.value()+1==pool.count.value(),
        out.1@.free==pool.free,out.1@.credit.resource()==pool.credit.resource(),
        owns(&out.1@,&old(slot).unwrap().ownership@),
        if pool.count.value()==2 {out.0==*old(slot) && final(slot).is_none()}
        else {out.0.is_none() && *final(slot)==*old(slot)},
{
    let ghost mut unlocked=false;
    LOCKED_SOURCE
    (detached,Tracked(rest))
}
// An arbitrary stale observation may force the locked path. Only a
// successful fast debit may consume the active share before locking.
fn drop_active<T>(slot:&mut Option<Counted<T>>,p:*mut Allocation<T>,owner:Counted<T>,seen:usize,
    Tracked(pool):Tracked<Pool<T>>)->(out:(Option<Counted<T>>,Tracked<Pool<T>>))
    requires linked(p,&pool),pool.count.value()>1,owner.ptr.as_ptr()==p,
        owns(&pool,&owner.ownership@),old(slot).is_some(),
        old(slot).unwrap().ptr.as_ptr()==p,owns(&pool,&old(slot).unwrap().ownership@),
    ensures linked(p,&out.1@),out.1@.count.value()+1==pool.count.value(),
        out.1@.free==pool.free,out.1@.credit.resource()==pool.credit.resource(),
        owns(&out.1@,&old(slot).unwrap().ownership@),
        if pool.count.value()==2 {out.0==*old(slot) && final(slot).is_none()}
        else {out.0.is_none() && *final(slot)==*old(slot)},
{
    let tracked mut current=pool;
    let probe=owner.release_if_shared(p,seen,Tracked(&mut current));
    DROP_SOURCE
}
// Zero selects the native load. A saved positive observation resumes
// the clone at its CAS loop, including the exhaustion branch.
fn clone_or_resume<T>(source:&Counted<T>,seen:usize,Tracked(s):Tracked<&mut Pool<T>>)
    ->(out:Option<Counted<T>>)
    requires linked(source.ptr.as_ptr(),old(s)),owns(old(s),&source.ownership@),
    ensures linked(source.ptr.as_ptr(),final(s)),owns(final(s),&source.ownership@),
        final(s).credit.resource()==old(s).credit.resource(),final(s).free==old(s).free,
        match out {
            None=>(seen==usize::MAX || old(s).count.value()==usize::MAX)
                && final(s).count.value()==old(s).count.value(),
            Some(new)=>seen<usize::MAX && new.ptr.as_ptr()==source.ptr.as_ptr()
                && owns(final(s),&new.ownership@) && final(s).count.value()==old(s).count.value()+1,
        },
{
    if seen==0 { source.clone_once(Tracked(&mut *s)) } else {
        let (granted,Ghost(tries))=source.clone_until_quiet(seen,Tracked(&mut *s));
        assert(tries<=2);
        granted
    }
}
enum Upgrade<T> { Closed, AnchorFull, PayloadFull, Active(Counted<Slot<T>>,Counted<T>) }

// The surviving weak observer owns the same anchor throughout. A
// saturated second retain unwinds only its provisional anchor credit.
fn retain_pair<T>(root_seen:usize,body_seen:usize,weak:&Counted<Slot<T>>,Tracked(roots):Tracked<Pool<Slot<T>>>,
    slot:&Option<Counted<T>>,Tracked(owners):Tracked<&mut Pool<T>>)
    ->(out:(Tracked<Pool<Slot<T>>>,Upgrade<T>))
    requires linked(weak.ptr.as_ptr(),&roots),owns(&roots,&weak.ownership@),
        slot.is_some() ==> linked(slot.unwrap().ptr.as_ptr(),old(owners))
            && owns(old(owners),&slot.unwrap().ownership@),
    ensures linked(weak.ptr.as_ptr(),&out.0@),owns(&out.0@,&weak.ownership@),
        out.0@.credit.resource()==roots.credit.resource(),out.0@.free==roots.free,
        final(owners).credit.resource()==old(owners).credit.resource(),final(owners).free==old(owners).free,
        slot.is_some() ==> linked(slot.unwrap().ptr.as_ptr(),final(owners))
            && owns(final(owners),&slot.unwrap().ownership@),
        !(out.1 is Active) ==> out.0@.count.value()==roots.count.value()
            && final(owners).count.value()==old(owners).count.value(),
        match out.1 {
            Upgrade::Closed=>slot.is_none() && out.0@==roots && *final(owners)==*old(owners),
            Upgrade::AnchorFull=>slot.is_some() && (root_seen==usize::MAX || roots.count.value()==usize::MAX)
                && *final(owners)==*old(owners),
            Upgrade::PayloadFull=>slot.is_some() && roots.count.value()<usize::MAX
                && root_seen<usize::MAX && (body_seen==usize::MAX || old(owners).count.value()==usize::MAX),
            Upgrade::Active(anchor,owner)=>slot.is_some() && root_seen<usize::MAX && body_seen<usize::MAX
                && roots.count.value()<usize::MAX && old(owners).count.value()<usize::MAX
                && anchor.ptr.as_ptr()==weak.ptr.as_ptr()
                && owner.ptr.as_ptr()==slot.unwrap().ptr.as_ptr()
                && owns(&out.0@,&anchor.ownership@) && owns(final(owners),&owner.ownership@)
                && linked(owner.ptr.as_ptr(),final(owners))
                && out.0@.count.value()==roots.count.value()+1
                && final(owners).count.value()==old(owners).count.value()+1,
        },
{
    let tracked mut current=roots;
    let pair=UPGRADE_SOURCE;
    let Some((anchor,retained))=pair else {return (Tracked(current),Upgrade::Closed);};
    match retained {
        Some(owner)=>(Tracked(current),Upgrade::Active(anchor,owner)),
        None=>{
            let rest=anchor.release(Tracked(current),|_:Slot<T>| ()).unwrap_err();
            (rest,Upgrade::PayloadFull)
        },
    }
}
// A still-live predecessor permits fast cancellation of an acquired
// successor. This path neither detaches nor destroys the saved owner.
fn cancel_pair<T>(direct:bool,root_seen:usize,body_seen:usize,weak:&Counted<Slot<T>>,Tracked(roots):Tracked<Pool<Slot<T>>>,
    slot:&Option<Counted<T>>,Tracked(owners):Tracked<&mut Pool<T>>)
    ->(out:(Tracked<Pool<Slot<T>>>,bool))
    requires linked(weak.ptr.as_ptr(),&roots),owns(&roots,&weak.ownership@),
        slot.is_some(),old(owners).count.value()>=2,
        linked(slot.unwrap().ptr.as_ptr(),old(owners)),
        owns(old(owners),&slot.unwrap().ownership@),
    ensures linked(weak.ptr.as_ptr(),&out.0@),owns(&out.0@,&weak.ownership@),
        out.0@.credit.resource()==roots.credit.resource(),out.0@.free==roots.free,
        out.0@.count.value()==roots.count.value(),final(owners).count.value()==old(owners).count.value(),
        final(owners).credit.resource()==old(owners).credit.resource(),final(owners).free==old(owners).free,
        linked(slot.unwrap().ptr.as_ptr(),final(owners)),
        owns(final(owners),&slot.unwrap().ownership@),
        out.1==(root_seen<usize::MAX && body_seen<usize::MAX
            && roots.count.value()<usize::MAX && old(owners).count.value()<usize::MAX),
{
    let (current,result)=retain_pair(root_seen,body_seen,weak,Tracked(roots),slot,Tracked(&mut *owners));
    match result {
        Upgrade::Active(anchor,owner)=>{
            let mut active=if direct { ACTIVE_CLONE } else {
                let admitted=ACTIVE_ADMIT;
                admitted.unwrap()
            };
            let owner=active.withdraw();
            assert(active.owner.is_none());
            let anchor=active.anchor;
            let p=owner.as_ptr();
            let seen=owner.strong_count(Tracked(&*owners));
            let retained=owner.release_if_shared(p,seen,Tracked(&mut *owners));
            assert(retained.is_ok());
            let rest=anchor.release(current,|_:Slot<T>| ()).unwrap_err();
            (rest,true)
        },
        _=>(current,false),
    }
}
fn cancel_guarded<T>(root_seen:usize,body_seen:usize,weak:&Counted<Slot<T>>,Tracked(roots):Tracked<Pool<Slot<T>>>,
    Tracked(guard):Tracked<&vstd::cell::pcell::PointsTo<Option<Counted<T>>>>,Tracked(owners):Tracked<&mut Pool<T>>)
    ->(out:(Tracked<Pool<Slot<T>>>,bool))
    requires linked(weak.ptr.as_ptr(),&roots),owns(&roots,&weak.ownership@),
        guard.id()==roots.credit.resource().value().value.id(),
        guard.value().is_some(),old(owners).count.value()>=2,
        linked(guard.value().unwrap().ptr.as_ptr(),old(owners)),
        owns(old(owners),&guard.value().unwrap().ownership@),
    ensures linked(weak.ptr.as_ptr(),&out.0@),owns(&out.0@,&weak.ownership@),
        out.0@.credit.resource()==roots.credit.resource(),out.0@.free==roots.free,
        out.0@.count.value()==roots.count.value(),final(owners).count.value()==old(owners).count.value(),
        final(owners).credit.resource()==old(owners).credit.resource(),final(owners).free==old(owners).free,
        linked(guard.value().unwrap().ptr.as_ptr(),final(owners)),
        owns(final(owners),&guard.value().unwrap().ownership@),
        out.1==(root_seen<usize::MAX && body_seen<usize::MAX
            && roots.count.value()<usize::MAX && old(owners).count.value()<usize::MAX),
{
    proof {weak.ownership.borrow().agree(&roots.credit);}
    let slot=weak.deref().borrow(Tracked(guard));
    cancel_pair(false,root_seen,body_seen,weak,Tracked(roots),slot,Tracked(&mut *owners))
}
struct ActiveCopy<T> {
    owner:Option<Counted<T>>,
    anchor:Counted<Slot<T>>,
}

impl<T> ActiveCopy<T> {
    fn borrow_active(&self)->(out:&T)
        requires self.owner.is_some(),
            self.owner.unwrap().ownership@.resource().ptr()==self.owner.unwrap().ptr.as_ptr(),
            self.owner.unwrap().ownership@.resource().is_init(),
        ensures *out==self.owner.unwrap().ownership@.resource().value().value,
    { ACTIVE_BORROW }

    fn withdraw(&mut self)->(out:Counted<T>)
        requires old(self).owner.is_some(),
        ensures final(self).owner.is_none(),out==old(self).owner.unwrap(),
            final(self).anchor==old(self).anchor,
    {
        ACTIVE_TAKE;
        owner
    }
}
struct ObserverCopy<T> {
    anchor:Counted<Slot<T>>,
}

#[verifier::spinoff_prover]
fn retire_observers<T>(weak:Counted<Slot<T>>,trace:Vec<(bool,usize,usize)>,Tracked(roots):Tracked<Pool<Slot<T>>>,
    Tracked(permit):Tracked<vstd::cell::pcell::PointsTo<Option<Counted<T>>>>)
    requires linked(weak.ptr.as_ptr(),&roots),owns(&roots,&weak.ownership@),
        roots.count.value()==1,permit.id()==roots.credit.resource().value().value.id(),
        permit.value().is_none(),
{
    let a=weak.as_ptr();
    let ghost saved=roots.credit.resource().value().value;
    // A copied observer outlives the payload and the original
    // observer. Its stale initial count must not reopen the slot.
    assert(roots.count.value()==1);
    let tracked mut current=roots;
    let (candidate,Ghost(attempts))=weak.clone_until_quiet(2,Tracked(&mut current));
    assert(attempts==2);
    let ObserverCopy{anchor:tail}=NATIVE_COPY;
    proof {tail.ownership.borrow().agree(&current.credit);}
    let guard=tail.deref();
    let Tracked(rest)=weak.release(Tracked(current),|_:Slot<T>| ()).unwrap_err();
    assert(rest.count.value()==1);
    let live_slot=use_ref(guard);
    let closed=live_slot.borrow(Tracked(&permit));
    let denied=upgrade_pair!(closed,entry,
        verus_exec_expr!({assert(false);a}),
        verus_exec_expr!({assert(false);entry.as_ptr()})
    );
    assert(denied.is_none());
    let (_,Ghost(visits),Ghost(spent))=drain_existing(tail,Tracked(rest),trace,|cell:Slot<T>| requires cell==saved, {
        let removed=cell.into_inner(Tracked(permit));
        assert(removed.is_none());
    });
    assert(visits<=2*trace.len() && spent<=3*trace.len()+1);
}


// Both allocation identities survive each handoff. The slot's own credit
// and the observer's root are fixed while their peers rotate.
spec fn active_rights<T>(weak:&Counted<Slot<T>>,anchor:&Counted<Slot<T>>,owner:&Counted<T>,
    roots:&Pool<Slot<T>>,owners:&Pool<T>,
    permit:&vstd::cell::pcell::PointsTo<Option<Counted<T>>>)->bool {
    &&& linked(weak.ptr.as_ptr(),roots) && roots.count.value()==2
    &&& linked(owner.ptr.as_ptr(),owners) && owners.count.value()==2
    &&& anchor.ptr.as_ptr()==weak.ptr.as_ptr()
    &&& owns(roots,&weak.ownership@) && owns(roots,&anchor.ownership@)
    &&& permit.id()==roots.credit.resource().value().value.id()
    &&& permit.value().is_some() && permit.value().unwrap().ptr.as_ptr()==owner.ptr.as_ptr()
    &&& owns(owners,&owner.ownership@) && owns(owners,&permit.value().unwrap().ownership@)
}

#[verifier::spinoff_prover]
fn live_handoffs<T>(weak:&Counted<Slot<T>>,initial:Counted<Slot<T>>,first_owner:Counted<T>,
    trace:&Vec<(bool,usize,usize)>,Tracked(initial_roots):Tracked<Pool<Slot<T>>>,
    Tracked(initial_owners):Tracked<Pool<T>>,
    Tracked(permit):Tracked<&mut vstd::cell::pcell::PointsTo<Option<Counted<T>>>>)
    ->(out:(Counted<Slot<T>>,Counted<T>,Tracked<Pool<Slot<T>>>,Tracked<Pool<T>>))
    requires active_rights(weak,&initial,&first_owner,&initial_roots,&initial_owners,old(permit)),
    ensures active_rights(weak,&out.0,&out.1,&out.2@,&out.3@,final(permit)),
        out.1.ptr.as_ptr()==first_owner.ptr.as_ptr(),final(permit).value()==old(permit).value(),
        out.2@.credit.resource()==initial_roots.credit.resource(),out.2@.free==initial_roots.free,
        out.3@.credit.resource()==initial_owners.credit.resource(),out.3@.free==initial_owners.free,
{
    let tracked mut owners=initial_owners;
    let tracked mut roots=initial_roots;
    let p=first_owner.as_ptr();
    let mut current=ActiveCopy{owner:Some(first_owner),anchor:initial};
    let mut i=0usize;
    while i<trace.len()
        invariant i<=trace.len(),current.owner.is_some(),
            active_rights(weak,&current.anchor,&current.owner.unwrap(),&roots,&owners,permit),
            current.owner.unwrap().ptr.as_ptr()==p,p==first_owner.ptr.as_ptr(),permit.value()==old(permit).value(),
            roots.credit.resource()==initial_roots.credit.resource(),roots.free==initial_roots.free,
            owners.credit.resource()==initial_owners.credit.resource(),owners.free==initial_owners.free,
        decreases trace.len()-i,
    {
        let seen=trace[i].2;
        proof {weak.ownership.borrow().agree(&roots.credit);}
        let slot=weak.deref();
        let occupied=slot.borrow(Tracked(&*permit));
        let (Tracked(expanded),pair)=retain_pair(0,0,weak,Tracked(roots),occupied,Tracked(&mut owners));
        let next=match pair {
            Upgrade::Active(anchor,owner)=>ACTIVE_ADMIT,
            _=>None,
        };
        let incoming=next.unwrap();
        assert(expanded.count.value()==3 && owners.count.value()==3);
        let replacement=incoming.owner.as_ref().unwrap();
        proof {replacement.ownership.borrow().agree(&owners.credit);}
        let held=incoming.borrow_active();
        let owner=current.withdraw();
        assert(current.owner.is_none());
        let anchor=current.anchor;
        let (removed,Tracked(rest))=drop_active(slot.borrow_mut(Tracked(&mut *permit)),
            p,owner,seen,Tracked(owners));
        assert(removed.is_none());
        let Tracked(left):Tracked<Pool<Slot<T>>> = anchor.release(Tracked(expanded),|_:Slot<T>| ()).unwrap_err();
        let still_live=use_ref(held);
        assert(*still_live==initial_owners.credit.resource().value().value);
        proof {roots=left;owners=rest;}
        current=incoming;
        i+=1;
    }
    (current.anchor,current.owner.unwrap(),Tracked(roots),Tracked(owners))
}

// Both allocation receipts originate here. A real observer remains
// live across the detached payload's callback and is the last root.
#[verifier::spinoff_prover]
fn checked_cycle<T>(value:T,trace:Vec<(bool,usize,usize)>)->(out:T)
    requires size_of::<Allocation<T>>()>0,size_of::<Allocation<Slot<T>>>()>0,
    ensures out==value,
{
    let (owner,Tracked(mut owners))=Counted::start(value);
    let p=owner.as_ptr();
    let ((anchor,Tracked(mut roots)),Tracked(mut permit))=INITIAL_SOURCE;
    let a=anchor.as_ptr();
    let ObserverCopy{anchor:weak}=NATIVE_DOWNGRADE;
    assert(owns(&roots,&anchor.ownership@));
    assert(owns(&roots,&weak.ownership@));
    assert(owns(&owners,&permit.value().unwrap().ownership@));
    let mut direct=ACTIVE_START;
    let (Tracked(roots),cloned)=cancel_pair(true,0,0,&direct.anchor,Tracked(roots),&direct.owner,Tracked(&mut owners));
    assert(cloned);
    let owner=direct.withdraw();
    assert(direct.owner.is_none());
    let anchor=direct.anchor;
    // A stale anchor observation retries. Exhaustion of the second
    // retain rolls back only that anchor. Both observations on the
    // next request are stale but valid and succeed on their retries.
    let (Tracked(roots),failed)=cancel_guarded(1,usize::MAX,&weak,Tracked(roots),Tracked(&permit),Tracked(&mut owners));
    assert(!failed && owners.count.value()==2 && roots.count.value()==2);
    let (Tracked(roots),granted)=cancel_guarded(1,1,&weak,Tracked(roots),Tracked(&permit),Tracked(&mut owners));
    assert(granted);
    assert(owners.count.value()==2 && roots.count.value()==2);
    assert(owns(&roots,&anchor.ownership@));
    assert(owns(&owners,&owner.ownership@));

    proof {weak.ownership.borrow().agree(&roots.credit);}
    let observer=weak.deref();
    // The original release loses its unlocked probe. A new pair
    // appears before it enters the lock. The survivor keeps a loan
    // through both the old payload debit and anchor field release.
    let pending=owner.release_if_shared(p,2,Tracked(&mut owners)).unwrap_err();
    let occupied=observer.borrow(Tracked(&permit));
    let (Tracked(roots),upgrade)=retain_pair(0,0,&weak,Tracked(roots),occupied,Tracked(&mut owners));
    let pair=match upgrade {
        Upgrade::Active(root,active)=>Some((root,active)),
        _=>None,
    };
    let (replacement,successor)=pair.unwrap();
    assert(roots.count.value()==3 && owners.count.value()==3);
    assert(owns(&roots,&anchor.ownership@));
    assert(owns(&owners,&pending.ownership@));
    proof {successor.ownership.borrow().agree(&owners.credit);}
    let live=successor.deref();
    let (detached,Tracked(owners))=release_locked(observer.borrow_mut(Tracked(&mut permit)),
        p,pending,Tracked(owners));
    assert(detached.is_none() && permit.value().is_some());
    let Tracked(roots)=anchor.release(Tracked(roots),|_:Slot<T>| ()).unwrap_err();
    assert(roots.count.value()==2 && owners.count.value()==2);
    assert(owns(&roots,&replacement.ownership@));
    assert(owns(&owners,&successor.ownership@));
    let held=use_ref(live);
    assert(*held==value);
    let (anchor,owner,Tracked(roots),Tracked(owners))=live_handoffs(&weak,replacement,successor,
        &trace,Tracked(roots),Tracked(owners),Tracked(&mut permit));
    let mut last_owner=ActiveCopy{anchor,owner:Some(owner)};
    let owner=last_owner.withdraw();
    let anchor=last_owner.anchor;
    let (last,remaining)=drop_active(observer.borrow_mut(Tracked(&mut permit)),p,owner,3,Tracked(owners));
    let detached=last.unwrap();
    let payload=detached.as_ptr();
    assert(payload==p);
    // The slot has been cleared and unlocked but the payload
    // has not yet run its finalizer. Neither count may change.
    let Tracked(mut last_pool)=remaining;
    let absent=observer.borrow(Tracked(&permit));
    let (Tracked(roots),outcome)=retain_pair(0,0,&weak,Tracked(roots),absent,Tracked(&mut last_pool));
    assert(outcome is Closed);
    assert(roots.count.value()==2 && last_pool.count.value()==1);
    let result=detached.release(Tracked(last_pool),|v:T|->(x:T) ensures x==v, {
        let closed=observer.borrow(Tracked(&permit));
        assert(closed.is_none());
        v
    }).unwrap();
    let Tracked(roots)=anchor.release(Tracked(roots),|_:Slot<T>| ()).unwrap_err();
    let absent=observer.borrow(Tracked(&permit));
    let refused=upgrade_pair!(absent,stored,
        verus_exec_expr!({assert(false);a}),
        verus_exec_expr!({assert(false);stored.as_ptr()})
    );
    assert(refused.is_none());
    retire_observers(weak,trace,Tracked(roots),Tracked(permit));
    result
}
}
"""


def checked_source():
    text = (HERE / "src/strong.rs").read_text()
    check_orders(text)
    projection = project(text)
    for original, mutation in [
        ("Send + Sync", "Send"),
        ("Box::into_raw(allocation)", "Box::leak(allocation)"),
        ("PhantomData<Box<Allocation<T>>>", "PhantomData<Allocation<T>>"),
        ("self.ptr.as_ref()", "self.ptr.as_mut()"),
        ("Box::from_raw(raw)", "Box::from_raw(self.as_ptr())"),
        ("continue,", "break,"),
        ("std::mem::forget(spent)", "drop(spent)"),
    ]:
        try:
            project(text.replace(original, mutation))
        except ValueError:
            continue
        raise ValueError(f"Strong mutation survived: {mutation}")
    weak = (HERE / "src/weak.rs").read_text()
    (init, pair, dispatch, downgrade, copy, start, admitted, cloned,
     borrow, take, locked) = locked_projection(weak)
    observer = weak.split("impl<T> Clone for Weak<T>", 1)[1].split("#[cfg(test)]", 1)[0]
    for old, new in [(method(weak.split("#[cfg(test)]", 1)[0], "downgrade"),
                      "Weak { anchor: self.anchor, }"),
                     (method(observer, "clone"), "Self { anchor: self.anchor, }"),
                     ("self.owner.take()", "self.owner.clone()"),
                     ("self.owner.as_deref()", "None"),
                     ("upgrade_pair!(self.owner,", "upgrade_pair!(None,"),
                     ("drop(owner);", ""), ("drop(slot),", "(),"),
                     ("Strong::strong_count", "|_| 1")]:
        try:
            locked_projection(weak.replace(old, new))
        except ValueError:
            continue
        raise ValueError(f"weak ownership mutation survived: {old}")
    return (projection.replace("LOCKED_SOURCE", locked).replace("UPGRADE_SOURCE", pair)
            .replace("INITIAL_SOURCE", init).replace("DROP_SOURCE", dispatch)
            .replace("ACTIVE_START", start).replace("ACTIVE_ADMIT", admitted)
            .replace("ACTIVE_CLONE", cloned).replace("ACTIVE_BORROW", borrow).replace("ACTIVE_TAKE", take)
            .replace("NATIVE_DOWNGRADE", downgrade).replace("NATIVE_COPY", copy))


def controls(source):
    cases = (
        ("clone_or_resume", "source.clone_until_quiet(seen,Tracked(&mut *s))",
         "source.clone_until_quiet(1,Tracked(&mut *s))"),
        ("cancel_pair", "let rest=anchor.release(current,|_:Slot<T>| ()).unwrap_err();", "let rest=current;"),
        ("live_handoffs", "anchor.release(Tracked(expanded),|_:Slot<T>| ()).unwrap_err()", "Tracked(expanded)"),
        ("clone_observed", "Some(cloned_owner!(Self, self, credit))", "None"),
        ("clone_retry", "return Err(previous)", "return Err(seen)"),
        ("clone_until_quiet", "Err(current)=>{candidate=current;proof {misses=misses+1;}}", "Err(_)=>return (None,Ghost(1nat))"),
        ("release_locked", "slot.as_ref().unwrap().strong_count(Tracked(&rest))", "0usize"),
        ("drop_active", "release_locked(slot,p,active,Tracked(current))", "(None,Tracked(current))"),
        ("retain_pair", "return (Tracked(current),Upgrade::Closed);", "return (Tracked(current),Upgrade::AnchorFull);"),
        ("retain_pair", "anchor.release(Tracked(current),|_:Slot<T>| ()).unwrap_err()", "Tracked(current)"),
    )
    for name, original, replacement in cases:
        # Ignore spacing, but refuse ambiguous mutations.
        pattern = r"\s*".join(map(re.escape, original.split()))
        mutated, changes = re.subn(pattern, replacement, source)
        if changes != 1:
            raise ValueError(f"review mutation for {name}")
        yield name, mutated


def verify_owner_controls(directory, verifier, source):
    target = Path(directory) / "owner_projection.rs"
    for function, mutant in controls(source):
        target.write_text(mutant)
        run = subprocess.run([verifier, str(target)],
                             cwd=HERE.parents[1], text=True, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT)
        expected = ("invariant not satisfied" if function == "live_handoffs"
                    else "postcondition not satisfied")
        if (not run.returncode or expected not in run.stdout or
                "owner_projection.rs" not in run.stdout or "verification results::" not in run.stdout):
            raise RuntimeError(f"unexpected result for {function}: {run.stdout}")


def verify_families(verifier, source, jobs, families):
    """Share only immutable source, never a mutable verifier input path."""
    def verify(family):
        check, *extra = family
        with tempfile.TemporaryDirectory() as directory:
            check(directory, verifier, source, *extra)

    if jobs == 1:
        for family in families:
            verify(family)
        return

    with ThreadPoolExecutor(max_workers=min(len(families), jobs)) as pool:
        runs = [pool.submit(verify, family) for family in families]
        try:
            for run in as_completed(runs):
                run.result()
        except BaseException:
            # Stop queued families. Active verifiers finish with their
            # private files in place before leaving the executor.
            for run in runs:
                run.cancel()
            raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--show", choices=("owner", "slab", "queue", "arena", "slot", "inline"),
                        help="write one generated Verus root to stdout without running Verus")
    parser.add_argument("-j", "--jobs", type=int, default=os.environ.get("RITSU_OWNER_JOBS", "1"),
                        help="parallel verifier families (default RITSU_OWNER_JOBS or 1)")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    boxes = runpy.run_path(str(HERE / "check-box.py"))
    slabs = runpy.run_path(str(HERE / "check-slab.py"))
    report, witness = boxes["check"](compact, exact, HELPERS["ordered"])
    # Trace generated include paths for run-proofs.py. Its dependency
    # scanner follows nested Rust includes from files opened by Python.
    for proof in ("weak_raw.rs", "index_overlap.rs", "support/owner_history.rs"):
        (HERE / "proofs" / proof).read_text()
    source = checked_source().replace('"weak_raw.rs"', f'"{HERE}/proofs/weak_raw.rs"')
    source += f'include!("{HERE}/proofs/support/owner_history.rs");\n'
    arenas = runpy.run_path(str(HERE / "check-arena.py"))
    slots = runpy.run_path(str(HERE / "check-slot.py"))
    if args.show:
        if args.show == "slot":
            slots["guard"](compact)
            source = slots["projection"]()
        elif args.show == "inline":
            slots["guard"](compact)
            source = slots["inline"]()
        elif args.show == "slab":
            source = slabs["project"](source, exact)
        elif args.show == "arena":
            _, source = arenas["projection"](source, exact)
        elif args.show == "queue":
            source = boxes["projection"](source, witness)
        print(source, end="")
        raise SystemExit(0)
    print(report)
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory) / "owner_projection.rs"
        target.write_text(source)
        verifier = os.environ.get("VERUS", ".tools/verus-x86-linux/verus")
        subprocess.run([verifier, str(target)], cwd=HERE.parents[1], check=True)
    verify_families(verifier, source, args.jobs, (
        (arenas["verify"], exact),
        (slabs["verify"], exact),
        (boxes["verify"], witness),
        (verify_owner_controls,),
        (slots["verify"], compact),
        (slots["verify_inline"],),
    ))
    print("Strong projection matched, twenty-four source and ten verifier mutations rejected.")
