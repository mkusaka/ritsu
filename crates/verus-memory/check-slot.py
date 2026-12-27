"""Recheck the production slot exchange with a movable raw Option permission."""
from pathlib import Path
import runpy
import subprocess

HERE = Path(__file__).resolve().parent
mutate = runpy.run_path(str(HERE.parents[1] / "scripts/mutate.py"))["mutate"]


def guard(compact):
    sources = [(HERE / "src" / path).read_text()
               for path in ("atomic_slot.rs", "atomic_slot_impl.rs", "atomic_slot_steps.rs")]
    sites = (
        (0, 'include!("atomic_slot_impl.rs");'),
        (0, """unsafe fn replace_cell<T>(cell: &UnsafeCell<Option<T>>, next: Option<T>) -> Option<T> {
            unsafe { cell.get().replace(next) }
        }"""),
        (1, 'include!("atomic_slot_steps.rs");'),
        (1, "pub struct AtomicSlot<T> {state:AtomicU8,data:UnsafeCell<Option<T>>,}"),
        (1, "unsafe impl<T: Send> Sync for AtomicSlot<T> {}"),
        (1, "pub fn new()->Self {Self {state:AtomicU8::new(EMPTY),data:UnsafeCell::new(None),}}"),
        (1, "atomic_slot_steps!(slot_methods);"),
        (1, "atomic_slot_api!(expose_slot);"),
        (1, "atomic_slot_steps!(leased_method, leased);"),
        (1, "pub(crate) struct LeasedSlot<T>(AtomicSlot<T>);"),
        (1, "pub(crate) fn exchange(&self,next:Option<T>)->Result<Option<T>,Option<T>>{self.0.exchange_held(next)}"),
        (2, "let prior=unsafe { replace_cell(&$this.data,$next) };"),
    )

    def validate(files):
        for index, expected in sites:
            if compact(files[index]).count(compact(expected)) != 1:
                raise ValueError(f"review AtomicSlot site {expected}")

    validate(sources)
    for index, expected in sites:
        changed = list(map(compact, sources))
        changed[index] = mutate(changed[index], compact(expected), "")
        try:
            validate(changed)
        except ValueError:
            continue
        raise ValueError(f"AtomicSlot site deletion survived: {expected}")
    return len(sites)


def projection():
    # Keep the public API, production macro, claim and release exactly
    # as in the SC PCell proof. Change only the permission representation.
    source = (HERE / "proofs/atomic_slot.rs").read_text()
    for old, new in (
        ('"../src/atomic_slot_steps.rs"', f'"{HERE}/src/atomic_slot_steps.rs"'),
        ("use vstd::cell::pcell::{PCell,PointsTo};",
         "use vstd::raw_ptr::{PointsTo,ptr_mut_read,ptr_mut_write};\nuse vstd::layout::size_of;"),
        ("data:PCell<Option<T>>", "data:*mut Option<T>"),
        ("Some(p) => p.id()==data.id() &&",
         "Some(p) => p.ptr()==data && p.is_init() && size_of::<Option<T>>()>0 &&"),
        ("fn new()->(out:Self)", """fn new(data:*mut Option<T>,Tracked(perm):Tracked<PointsTo<Option<T>>>)->(out:Self)
                    requires perm.ptr()==data,perm.is_uninit(),size_of::<Option<T>>()>0,"""),
        ("let (data,Tracked(perm))=PCell::new(None);",
         "let tracked mut perm=perm; ptr_mut_write(data,Tracked(&mut perm),None);"),
        ("let ghost prior_contents=*permission.value();",
         "let ghost prior_contents=permission.value();"),
        ("let $prior=$cell.data.replace(Tracked(&mut permission),$value);",
         """let $prior=ptr_mut_read($cell.data,Tracked(&mut permission));
                    assert(permission.is_uninit());
                    ptr_mut_write($cell.data,Tracked(&mut permission),$value);
                    assert(permission.is_init());"""),
        ("*permission.value()==$next", "permission.value()==$next"),
        ("permission.is_exclusive(access.tracked_borrow());",
         "permission.is_disjoint(access.tracked_borrow());"),
    ):
        if source.count(old) != 1:
            raise ValueError(f"review AtomicSlot projection: {old}")
        source = source.replace(old, new)
    return with_lease(source)


def with_lease(source):
    """Reuse the checked exchange matcher and the CAS winner's raw movement."""
    exclusive = (HERE / "proofs/exclusive_slot.rs").read_text()
    head = exclusive.split("macro_rules! exclusive_lease {", 1)[1].split("=> {", 1)[0]
    start = source.index("let tracked mut permission=token.tracked_unwrap();")
    end = source.index("Ok($result)", start)
    commit = source[start:end].replace("$cell", "$p").replace("$publish", "$release")
    lease = """=> {
        verus! {
            impl<T> AtomicSlot<T> {
                fn exchange_held(&$this,$next:Option<T>)->(out:Result<Option<T>,Option<T>>)
                    requires $this.wf(),
                    ensures match out {
                        Err(v)=>v==$next,
                        Ok(v)=>v.is_some()!=$next.is_some(),
                    },
                {
                    let ($expected,$after)=$choice;
                    let tracked token;
                    let $claim=atomic_with_ghost!(&$a.state => swap(BUSY);
                        update was -> now;
                        ghost access => {
                            token=access;
                            access=None;
                        }
                    );
                    if $seen!=$want {
                        if $wrong!=BUSY {
                            let tracked mut saved=token.tracked_unwrap();
                            atomic_with_ghost!(&$restore.state => store($tag);
                                ghost access => {
                                    if access.is_some() {
                                        saved.is_disjoint(access.tracked_borrow());
                                        assert(false);
                                    }
                                    assert(saved.ptr()==$restore.data);
                                    access=Some(saved);
                                }
                            );
                        }
                        return Err($reject);
                    }
                    MOVEMENT
                    Ok($result)
                }
            }
        }
    };
}
atomic_slot_steps!(raw_lease,leased);
"""
    return source + "\nmacro_rules! raw_lease {" + head + lease.replace("MOVEMENT", commit.rstrip())


def verify(directory, verifier, _owner, compact):
    sites = guard(compact)
    source = projection()
    target = Path(directory) / "slot_projection.rs"
    command = [verifier, str(target)]
    target.write_text(source)
    subprocess.run(command, cwd=HERE.parents[1], check=True)
    controls = (
        ("ptr_mut_write($cell.data,Tracked(&mut permission),$value);",
         "assert(permission.is_init())"),
        ("ptr_mut_write($p.data,Tracked(&mut permission),$value);",
         "assert(permission.is_init())"),
        ("saved.is_disjoint(access.tracked_borrow());", "assert(false)"),
    )
    for remove, marker in controls:
        target.write_text(mutate(source, remove, ""))
        run = subprocess.run(command, text=True, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, cwd=HERE.parents[1])
        if not run.returncode or "assertion failed" not in run.stdout or marker not in run.stdout:
            raise RuntimeError(f"unexpected AtomicSlot control: {run.stdout}")
    print(f"AtomicSlot projection matched. {sites} site and {len(controls)} raw controls rejected.")


def inline():
    """Run the exclusive slot proof on caller-supplied storage inside InlineQueue."""
    proof = HERE / "proofs"
    slot = (proof / "exclusive_slot.rs").read_text()
    for old, new in (
        ('"../src/atomic_slot_steps.rs"', f'"{HERE}/src/atomic_slot_steps.rs"'),
        ("use vstd::cell::pcell::{PCell,PointsTo};",
         "use vstd::raw_ptr::{PointsTo,ptr_mut_read,ptr_mut_write};"),
        ("data:PCell<Option<T>>", "data:*mut Option<T>"),
        ("*self.access@.value()", "self.access@.value()"),
        ("self.access@.id()==self.data.id()", "self.access@.ptr()==self.data && self.access@.is_init()"),
        ("pub fn new()->(out:Self)", """pub fn new(data:*mut Option<T>,Tracked(raw):Tracked<PointsTo<Option<T>>>)->(out:Self)
                    requires raw.ptr()==data,raw.is_uninit(),"""),
        ("let (data,access)=PCell::new(None);", """let tracked mut raw=raw; ptr_mut_write(data,Tracked(&mut raw),None);
                    let access=Tracked(raw);"""),
    ):
        slot = mutate(slot, old, new)
    for field in ("$cell", "$p"):
        slot = mutate(slot,
                      f"let $prior={field}.data.replace(Tracked({field}.access.borrow_mut()),$value);",
                      f"""let $prior=ptr_mut_read({field}.data,Tracked({field}.access.borrow_mut()));
                    assert({field}.access@.is_uninit());
                    ptr_mut_write({field}.data,Tracked({field}.access.borrow_mut()),$value);
                    let ghost initialized={field}.access@.is_init();
                    assert(initialized);""")
    slot = mutate(slot, "fn main(){}", RAW_RETIRE)
    source = (proof / "inline_queue.rs").read_text()
    for name in ("transport_close.rs", "support/inline_transfer.rs"):
        source = mutate(source, f'"{name}"', f'"{proof}/{name}"')
    for old, new in (
        ('include!("exclusive_slot.rs");', slot),
        ("fn new_inline<T>()->(q:Inline<T>)", """fn new_inline<T>(storage:Vec<*mut Option<T>>,
    Tracked(rights):Tracked<Map<u8,vstd::raw_ptr::PointsTo<Option<T>>>>)->(q:Inline<T>)
    requires storage.len()==7,
        forall|i:u8| i<7 ==> #[trigger] rights.dom().contains(i)
            && rights[i].ptr()==storage@[i as int] && rights[i].is_uninit(),"""),
        ("while cells.len()<7", """let tracked mut unused=rights;
    while cells.len()<7"""),
        ("invariant cells.len()<=7,", """invariant storage.len()==7,cells.len()<=7,
            forall|i:u8| cells.len()<=i<7 ==> #[trigger] unused.dom().contains(i)
                && unused[i].ptr()==storage@[i as int] && unused[i].is_uninit(),"""),
        ("{cells.push(AtomicSlot::new());}", """{
        let i=cells.len();
        assert(unused.dom().contains(i as u8));
        let tracked raw=unused.tracked_remove(i as u8);
        cells.push(AtomicSlot::new(storage[i],Tracked(raw)));
    }"""),
    ):
        source = mutate(source, old, new)
    return source + ARRAY_RETIRE


RAW_RETIRE = """
verus! {
impl<T> AtomicSlot<T> {
    pub closed spec fn address(&self)->*mut Option<T> {self.data}

    pub fn retire(self)->(out:(Option<T>,Tracked<PointsTo<Option<T>>>))
        requires self.wf(),
        ensures out.0==self.value(),out.1@.ptr()==self.address(),out.1@.is_uninit(),
    {
        let Tracked(mut raw)=self.access;
        let value=ptr_mut_read(self.data,Tracked(&mut raw));
        assert(raw.is_uninit());
        (value,Tracked(raw))
    }
}
}
"""


ARRAY_RETIRE = """
verus! {
type SpentCell<T>=(Option<T>,Tracked<vstd::raw_ptr::PointsTo<Option<T>>>);
spec fn spent<T>(cell:&AtomicSlot<T>,out:&SpentCell<T>)->bool {
    &&& out.0==cell.value()
    &&& out.1@.ptr()==cell.address()
    &&& out.1@.is_uninit()
}

#[verifier::spinoff_prover]
fn take_inline<T>(q:Inline<T>)->(out:Vec<SpentCell<T>>)
    requires ready(&q) || sealed_inline(&q),
    ensures out.len()==7,
        forall|j:int| 0<=j<7 ==> #[trigger] spent(&q.cells@[j],&out@[j]),
{
    let mut remaining=q.cells;
    let mut out=Vec::<SpentCell<T>>::new();
    while out.len()<7
        invariant ready(&q) || sealed_inline(&q),
            out.len()+remaining.len()==7,
            forall|j:int| 0<=j<remaining.len() ==>
                #[trigger] remaining@[j]==q.cells@[out.len()+j],
            forall|j:int| 0<=j<out.len() ==> #[trigger] spent(&q.cells@[j],&out@[j]),
        decreases 7-out.len(),
    {
        let id=out.len() as u8;
        assert(matches_slot(&q,id));
        assert(remaining@[0]==q.cells@[id as int]);
        let cell=remaining.remove(0);
        assert(cell==q.cells@[id as int]);
        let item=cell.retire();
        assert(spent(&q.cells@[id as int],&item));
        out.push(item);
    }
    out
}
}
"""


def verify_inline(directory, verifier, _owner):
    source = inline()
    target = Path(directory) / "inline_projection.rs"
    command = [verifier, str(target)]
    target.write_text(source)
    subprocess.run(command, cwd=HERE.parents[1], check=True)
    for field in ("$cell", "$p"):
        remove = f"ptr_mut_write({field}.data,Tracked({field}.access.borrow_mut()),$value);"
        target.write_text(mutate(source, remove, ""))
        run = subprocess.run(command, text=True, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, cwd=HERE.parents[1])
        marker = "assert(initialized)"
        if not run.returncode or "assertion failed" not in run.stdout or marker not in run.stdout:
            raise RuntimeError(f"unexpected InlineQueue control: {run.stdout}")
    target.write_text(mutate(source, "remaining.remove(0)", "remaining.remove(if out.len()==0 {1usize} else {0usize})"))
    run = subprocess.run(command, text=True, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, cwd=HERE.parents[1])
    if not run.returncode or "assertion failed" not in run.stdout or "assert(cell==q.cells@" not in run.stdout:
        raise RuntimeError(f"unexpected InlineQueue order control: {run.stdout}")
    print("InlineQueue raw projection matched. Missing writes and swapped disposal rejected.")
