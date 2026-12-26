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
            bits.intersects(Flags::IN | Flags::RDHUP),
            bits.contains(Flags::OUT),
            bits.intersects(Flags::ERR | Flags::HUP),
        );
        if read {
            interest.readers.notify_guarded();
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
