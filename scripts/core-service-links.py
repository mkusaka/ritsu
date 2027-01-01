"""Verify the shared room and driver service cuts; accepts the pinned TLA arguments."""
from hashlib import sha256
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from rust_source import Source
from wrong_rules import ROOT, VERUS

CORE = ROOT / "crates/ritsu/src/core"
PROOFS = ROOT / "crates/ritsu-core-proto/proofs"
TEMPORAL = ROOT / "crates/verus-async/temporal"


def body(file, name):
    path = CORE / file
    found = [(a, b) for n, _, a, b, _ in Source(path).functions if n == name]
    if len(found) != 1:
        raise ValueError(f"expected one {file}:{name}")
    a, b = found[0]
    return path.read_text()[a:b]


def main(args):
    # Native-effect adapters: the real collect loop selects a matching live
    # source under its lock and passes the same batch to the timer scan.
    # The timer cuts reuse the store/sample/guard mapping of proof/link-premises;
    # timers.rs and readiness.rs proof roots verify the receipt contracts.
    cuts = [
        ("driver.rs", "collect", "1e8cee8437e17f4dbb6980845a40deb457707e8c8d6da791cf7f1e285b7a4878"),
        ("source.rs", "set", "02a911f2c6d076665d8a2dcc2b6fb26dce8b12515a4f3df1718adb1df737dcca"),
        ("timers.rs", "read_first", "cfe38809fdf1b1364ee3158b30fb107e0316b7b40e0f03b450061bb19548f1d9"),
        ("timers.rs", "publication", "861323f90a3c866de880275396441901850d262da9021b586dc4d95d72838382"),
        ("timers.rs", "take_due", "d7631555da365fcc769d6ee2c393c169935dafbdd2900f95b8c01fe4a2bc26bc"),
        ("room.rs", "give_back_at", "d6e74bf57b2c06ce31715d63df4d224ee168b3f5091d97034f01f1bc1284ec43"),
        ("room.rs", "settle", "b75bd4e6927fe8cb12c11d1bc71faaaf63530d1460104fa0a2ac58c69627e4ef"),
        ("room.rs", "serve", "7cae18340c9e2b1e32fad2d7caf2f9f14591b58d6d6e0b32c89baa4d74a88d25"),
    ]
    for file, name, digest in cuts:
        code = re.sub(r"//[^\n]*", "", body(file, name))
        if sha256(" ".join(code.split()).encode()).hexdigest() != digest:
            raise SystemExit(f"review service cut: {file}:{name}")
    deliver = body("driver.rs", "deliver")
    dispatch = "crate::moving_core::task::deliver(&mut scratch.wakers);"
    if deliver.count(dispatch) != 1:
        raise SystemExit("review the selected batch at Driver::deliver")
    projected = deliver.replace(dispatch, "deliver_batch(scratch);")
    template = (PROOFS / "support/core_service.rs").read_text()
    template = template.replace('include!("role_progress.rs")', f'include!("{TEMPORAL}/role_progress.rs")')
    room = re.sub(r'#\[path = "([^"]+)"\]',
                  lambda m: f'#[path = "{(PROOFS / m[1]).resolve()}"]', (PROOFS / "room.rs").read_text())
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as folder:
        folder = Path(folder)
        root = folder / "room.rs"
        root.write_text(room + "\nmod core_service;\n")
        module = folder / "core_service.rs"
        command = [VERUS, *args, root]
        module.write_text(template.replace("/* DRIVER_DELIVER */", projected))
        subprocess.run(command, check=True)
        # Swapping the actual dispatch calls preserves syntax, but the wake is lost.
        bad = projected.replace("self.collect(scratch);", "").replace(
            "deliver_batch(scratch);", "deliver_batch(scratch); self.collect(scratch);")
        module.write_text(template.replace("/* DRIVER_DELIVER */", bad))
        refused = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if refused.returncode != 1 or "postcondition not satisfied" not in refused.stdout or "final(scratch).called" not in refused.stdout:
            raise SystemExit(refused.stdout)
        print("Rejected calling the batch before collection.")


if __name__ == "__main__":
    main(sys.argv[1:])
