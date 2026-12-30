"""Compare both native delivery sites with the registry proof boundary."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
compact = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))["compact"]
DISPATCH = {
    "linux": """
        let Some(interest) =
            lookup(&self.table.lock().unwrap().live, id).and_then(Weak::upgrade)
        else {
            continue;
        };
        let bits = event.flags;
        let (read, write) = directions(
            bits.intersects(Flags::IN | Flags::RDHUP | Flags::PRI),
            bits.contains(Flags::OUT),
            bits.intersects(Flags::ERR | Flags::HUP),
        );
        if read {
            interest.report_read(
                bits.intersects(Flags::RDHUP | Flags::HUP | Flags::ERR | Flags::PRI),
            );
        }
        if write {
            interest.writers.notify_guarded();
        }
    """,
    "kqueue": """
        let Some(interest) =
            lookup(&self.table.lock().unwrap().live, id).and_then(Weak::upgrade)
        else {
            continue;
        };
        let filter = event.filter();
        let (read, write) = directions(
            matches!(filter, Filter::Read(_)),
            matches!(filter, Filter::Write(_)),
            event.flags().intersects(Flags::EOF | Flags::ERROR),
        );
        if read {
            interest.readers.notify_guarded();
        }
        if write {
            interest.writers.notify_guarded();
        }
    """,
}


def check(driver, text):
    if text.count(compact(DISPATCH[driver])) != 1:
        raise ValueError(f"review {driver} delivery against registry.rs")


for name in DISPATCH:
    source = compact((ROOT / "crates/ritsu/src/io" / f"{name}.rs").read_text())
    check(name, source)
    for cut in (".and_then(Weak::upgrade)", "ifread{", "ifwrite{"):
        try:
            check(name, source.replace(cut, ""))
        except ValueError:
            continue
        raise ValueError(f"accepted {name} mutation at {cut}")
    print(f"Checked {name} event dispatch and rejected three mutations.")


# Tie registry::epoll_read and readiness::racing_report to publication and CAS.
readiness = compact((ROOT / "crates/ritsu/src/io/readiness.rs").read_text())
for fragment, mutation in (
    ("""fn report_read(&self, stop: bool) {
        self.stream.update(Ordering::AcqRel, Ordering::Acquire, |word| {
            report_read(word, stop)
        });
        self.readers.notify_guarded();
    }""", "report_read(word,stop)"),
    ("stream.compare_exchange(seen, next, Ordering::AcqRel, Ordering::Acquire)", "seen,"),
):
    expected = compact(fragment)
    if readiness.count(expected) != 1 or expected in readiness.replace(mutation, ""):
        raise ValueError(f"review stream drain against readiness.rs: {mutation}")
print("Checked publication before wake and snapshot CAS; rejected two mutations.")


RELOCATE = compact("""
        let mut at = self.at.lock().unwrap();
        let place = self.place.load(Ordering::SeqCst);
        let here = current();
        // Another waiter can have moved it meanwhile.
        if place == SETTLED || place == here.as_ref().map_or(SHARED, address) {
            return Ok(());
        }
        let (queue, place) = match here {
            Some(queue) if !at.moved => {
                let place = address(&queue);
                (queue, place)
            }
            _ => (Reactor::get()?, SETTLED),
        };
        // Add first. The new queue reports readiness that already exists, so
        // nothing depends on events still in the old one.
        let key = queue.insert(fd, interest)?;
        let old = std::mem::replace(
            &mut *at,
            Registration {
                queue,
                key,
                moved: true,
            },
        );
        self.place.store(place, Ordering::SeqCst);
        old.queue.remove(fd, old.key);
        Ok(())
""")
worker = compact((ROOT / "crates/ritsu/src/io/worker.rs").read_text())
body = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))["body"]


def relocation(text):
    if body(text, "fn relocate(") != RELOCATE:
        raise ValueError("review worker migration against registry.rs")
    for marker in ("constSHARED:usize=0;", "constSETTLED:usize=1;"):
        if text.count(marker) != 1:
            raise ValueError("review placement sentinels")


relocation(worker)
for cut in ("if!at.moved", "old.queue.remove(fd,old.key);", "moved:true,",
            "self.place.store(place,Ordering::SeqCst);", "queue.insert(fd,interest)?"):
    try:
        relocation(worker.replace(cut, ""))
    except ValueError:
        continue
    raise ValueError(f"accepted migration mutation at {cut}")
print("Checked registration migration and rejected five mutations.")
