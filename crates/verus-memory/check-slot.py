"""Recheck the production slot exchange with a movable raw Option permission."""
from pathlib import Path
import subprocess

HERE = Path(__file__).resolve().parent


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
        changed[index] = changed[index].replace(compact(expected), "", 1)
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
        ("fn new()->(out:Self)", """fn new(data:*mut Option<T>,Tracked(mut perm):Tracked<PointsTo<Option<T>>>)->(out:Self)
                    requires perm.ptr()==data,perm.is_uninit(),size_of::<Option<T>>()>0,"""),
        ("let (data,Tracked(perm))=PCell::new(None);",
         "ptr_mut_write(data,Tracked(&mut perm),None);"),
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
        if source.count(remove) != 1:
            raise ValueError(f"review AtomicSlot mutation: {remove}")
        target.write_text(source.replace(remove, ""))
        run = subprocess.run(command, text=True, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, cwd=HERE.parents[1])
        if not run.returncode or "assertion failed" not in run.stdout or marker not in run.stdout:
            raise RuntimeError(f"unexpected AtomicSlot control: {run.stdout}")
    print(f"AtomicSlot projection matched. {sites} site and {len(controls)} raw controls rejected.")
