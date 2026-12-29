#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/field_line.rs"]
mod field_line;
fn main() {}

verus! {
// Only structural properties of validated names and values are needed here.
fn field_roundtrip(name: &[u8], value: &[u8]) -> (wire: Vec<u8>)
    requires
        name.len() > 0,
        forall|j: int| 0 <= j < name.len() ==> #[trigger] name@[j] > 32 && name@[j] != 58,
        forall|j: int| 0 <= j < value.len() ==> #[trigger] value@[j] != 13 && value@[j] != 10 && value@[j] != 0,
    ensures
        wire@ == name@ + seq![58u8, 32u8] + value@ + seq![13u8, 10u8],
        forall|j: int| 0 <= j < wire.len() - 2 ==> #[trigger] wire@[j] != 13 && wire@[j] != 10 && wire@[j] != 0,
{
    let mut wire = Vec::new();
    field_line::write_field(&mut wire, name, value);
    let line = &wire[..wire.len() - 2];
    proof {
        assert(line@ =~= name@ + seq![58u8, 32u8] + value@);
        assert forall|j: int| 0 <= j < wire.len() - 2 implies
            #[trigger] wire@[j] != 13 && wire@[j] != 10 && wire@[j] != 0 by {
            if j < name.len() { assert(wire@[j] == name@[j]); }
            else if j >= name.len() + 2 { assert(wire@[j] == value@[j - name.len() - 2]); }
        }
        assert(line@[0] == name@[0]);
        assert(line@[name.len() as int] == 58);
    }
    let result = field_line::field_colon(line, 0, 1);
    proof {
        assert(result == Ok(name.len())) by {
            assert forall|i: int| 0 <= i < line.len() && #[trigger] line@[i] == 58
                && (forall|j: int| 0 <= j < i ==> #[trigger] line@[j] != 58)
                implies i == name.len() by {
                if i < name.len() { assert(line@[i] == name@[i]); }
            }
            assert(line@[name.len() - 1] == name@[name.len() - 1]);
        }
        assert(line@.take(name.len() as int) =~= name@);
        assert(line@.skip(name.len() + 2) =~= value@);
    }
    wire
}
}
