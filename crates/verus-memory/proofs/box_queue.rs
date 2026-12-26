// Each grant is paired with exactly one destructive claim. RMW
// linearization and the representation of raw cells remain TCB.
include!("tickets.rs");
include!("support/box_mask.rs");
verus! {
fn single_transfer<T>(bits:u8, value:T) -> (out:T)
    requires 0 < bits < 128,
    ensures out == value,
{
    proof {selection(bits);}
    let (index, remaining) = select(bits);
    let mut cell = Some(value);
    let word = append([0u8;8], index);
    assert(contents(word)[0] == index);
    let after = remove(word);
    assert(after[7] == 0);
    assert(contents(word)[0] == word@[0]);
    let result = cell.take().unwrap();
    let free = remaining | released(word[0]);
    assert(free == bits && cell.is_none());
    result
}
}
