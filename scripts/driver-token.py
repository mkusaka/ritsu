"""Retain the fixed driver occupancy projection for the separate iRC11 model."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
IO = ROOT / "crates/ritsu/src/io"
helpers = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))
compact, body = helpers["compact"], helpers["body"]


def occupancy_edges(name, driver, text, worker):
    """Only the owner registers in its queue, and it never reads a stale zero.

    Each change stores the table length under the table lock, so the stores
    follow the order of the changes. Both callers of insert take the queue of
    the current thread or the shared queue, which is never asked.
    """
    store = "self.occupancy.set(table.live.len());"
    insert = body(driver, "fn insert(" if name == "linux" else "fn insert_with(")
    lock = "letmuttable=self.table.lock().unwrap();"
    publication = "publish(&muttable.live,token,Arc::downgrade(interest));" + store
    if not insert.startswith(lock) or publication not in insert:
        raise ValueError(f"review {name} registration count")
    remove = body(driver, "fn remove(")
    dropped = "detach(&muttable.live,token);" + store + "drop(table);" if name == "linux" else "});" + store
    if not remove.startswith(lock) or dropped not in remove or driver.count("occupancy.set(") != 2:
        raise ValueError(f"review {name} removal count")
    if body(driver, "fn vacant(") != "self.occupancy.vacant()":
        raise ValueError(f"review {name} occupancy query")
    if (body(text, "fn set(") != "self.0.store(registered,Ordering::Relaxed);" or
            body(text, "fn vacant(") != "self.0.load(Ordering::Relaxed)==0"):
        raise ValueError("review occupancy accesses")
    nearest = body(worker, "fn nearest(")
    if (not nearest.startswith("let(queue,place)=matchcurrent(){Some(queue)=>{") or
            "None=>(Reactor::get()?,SHARED)," not in nearest or
            worker.count(".insert(fd,interest)") != 2 or
            "lethere=current();" not in body(worker, "fn relocate(") or
            worker.count("CURRENT.replace(") != 1):
        raise ValueError("review who registers in a private queue")


def check_occupancy(text, worker):
    if text.count("occupancy_access!(native_count);") != 1:
        raise ValueError("review occupancy implementation")
    text += compact((IO / "occupancy_access.rs").read_text())
    count = 0
    for name in ("linux", "kqueue"):
        driver = compact((IO / (name + ".rs")).read_text())
        occupancy_edges(name, driver, text, worker)
        store = "self.occupancy.set(table.live.len());"
        for broken in (
            (driver.replace("Arc::downgrade(interest));" + store, "Arc::downgrade(interest));"), text, worker),
            (driver.replace(store + "drop(table);", "drop(table);" + store)
             if name == "linux" else driver.replace("});" + store, "});"), text, worker),
            (driver, text.replace("load(Ordering::Relaxed)==0", "load(Ordering::Relaxed)==1"), worker),
            (driver, text, worker.replace("lethere=current();", "lethere=self.any();")),
        ):
            if broken == (driver, text, worker):
                raise ValueError("missing occupancy mutation")
            try:
                occupancy_edges(name, *broken)
            except ValueError:
                count += 1
                continue
            raise ValueError(f"accepted broken {name} occupancy")
    print(f"Rejected {count} occupancy mutations")


if __name__ == "__main__":
    check_occupancy(compact((IO / "parker.rs").read_text()),
                    compact((IO / "worker.rs").read_text()))
