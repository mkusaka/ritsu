"""Project Strong's production method bodies onto the SC permission model.

Only the first attempt is checked under an exclusive atomic permission.
The iRC11 clients separately account for interference. No unsafe code is
compiled into the verifier. The two Box conversions and NonNull::as_ref
remain boundary operations, guarded here by exact source checks.
"""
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
    raise ValueError(f"review Strong::{name} extraction")


def exact(text, name, wanted):
    actual = method(text, name)
    if compact(actual) != compact(wanted):
        raise ValueError(f"review Strong::{name} projection")
    return actual


def project(text):
    source = compact(text)
    for bound in ("Send", "Sync"):
        declaration = f"unsafe impl<T: Send + Sync> {bound} for Strong<T> {{}}"
        if compact(declaration) not in source:
            raise ValueError(f"review Strong {bound} bounds")
    exact(text, "new", """
        let allocation = Box::new(owner_init!(value, []));
        Self {
            ptr: owner_pointer!(new Box::into_raw(allocation)),
            ownership: PhantomData,
        }
    """)
    exact(text, "drop", """
        release_owner!(self, raw, unsafe { drop(Box::from_raw(raw)) },);
    """)
    exact(text, "release_if_shared", """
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
    # A single atomic permission excludes intervening writes. Make retry
    # and exhaustion explicit exits and add the share only after success.
    setup, iteration = clone.split("loop", 1)
    setup = setup.strip().replace("OBSERVE", "Tracked(&s.count)")
    attempt = iteration.strip()[1:-1].strip().replace("[]", "[permission]")
    attempt = re.sub(r'panic!\("strong count exhausted"\)|continue', "return None", attempt)
    mint = re.search(r"return\s+(cloned_owner!\([^)]+\))", attempt)
    if not mint:
        raise ValueError("review minted owner")
    attempt = attempt[:mint.start()] + "()" + attempt[mint.end():]
    handle = mint[1].replace("PhantomData", "credit")
    count = re.sub(r"\[\]\s*\)$", "[sc permission])", count)
    return (TEMPLATE.replace("POINTER_BODY", pointer).replace("DEREF_BODY", deref)
            .replace("COUNT_BODY", count).replace("CLONE_LOAD", setup)
            .replace("CLONE_CAS", attempt).replace("CLONE_HANDLE", handle))

def locked_projection(text):
    text = text.split("#[cfg(test)]", 1)[0]
    exact(text, "new", """
        let owner = Strong::new(value);
        let anchor = anchor_start!(owner.clone(), entry, Mutex::new(entry), cell, Strong::new(cell),);
        Self { owner: Some(owner), anchor, }
    """)
    exact(text, "downgrade", "Weak { anchor: self.anchor.clone(), }")
    exact(text, "deref", 'self.owner.as_deref().expect("active owner")')
    active, weak = text.split("impl<T> Clone for Weak<T>", 1)
    exact(active, "clone", "self.clone_with(Strong::clone)")
    exact(weak, "clone", "Self { anchor: self.anchor.clone(), }")
    exact(text, "drop", """
        let owner = self.owner.take().expect("active owner");
        release_or_lock!(
            owner.release_if_shared(),
            (),
            active => release_locked(&self.anchor, active, Strong::strong_count),
        )
    """)
    exact(text, "upgrade", "self.upgrade_with(Strong::clone)")
    exact(text, "upgrade_with", """
        let slot = self.anchor.lock().unwrap_or_else(|poison| poison.into_inner());
        let (anchor, owner) = upgrade_pair!(slot, payload, self.anchor.clone(), retain(payload))?;
        Some(StrongWithWeak { owner: Some(owner), anchor, })
    """)
    exact(text, "clone_with", """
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
    release = compact(locked).split(";", 1)[1]
    return (release.replace("drop(owner);", "let Tracked(rest)=nonfinal(p,Tracked(pool),owner.ownership);")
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
        let seen=previous;
        let permission=Tracked(&mut s.count);
        CLONE_CAS
        assert(previous==seen);
        assert(seen<18446744073709551615);
        let tracked fresh=s.credit.split_to(unit());
        let credit=Tracked(fresh);
        Some(CLONE_HANDLE)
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
}
"""


def checked_source():
    text = (HERE / "src/strong.rs").read_text()
    projection = project(text)
    for original, mutation in [
        ("Send + Sync", "Send"),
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
    locked = locked_projection(weak)
    for old, new in [("drop(owner);", ""), ("drop(slot),", "(),"),
                     ("Strong::strong_count", "|_| 1")]:
        try:
            locked_projection(weak.replace(old, new))
        except ValueError:
            continue
        raise ValueError(f"weak ownership mutation survived: {old}")
    return projection.replace("LOCKED_SOURCE", locked)


if __name__ == "__main__":
    projected = checked_source()
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory) / "owner_projection.rs"
        source = projected.replace('"weak_raw.rs"', f'"{HERE}/proofs/weak_raw.rs"')
        target.write_text(source)
        subprocess.run([os.environ.get("VERUS", ".tools/verus-x86-linux/verus"), str(target)],
                       cwd=HERE.parents[1], check=True)
    print("Strong method projection matched and eight source mutations were rejected.")
