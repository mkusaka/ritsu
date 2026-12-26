// Each grant is paired with exactly one destructive claim. RMW
// linearization and the representation of raw cells remain TCB.
include!("tickets.rs");
include!("../src/box_steps.rs");

macro_rules! check_box {
    (fn released($i:ident:u8) -> u8 $bit:block
     fn select($b:ident:u8) -> (u8,u8) $pick:block) => {
        verus! {
            fn released($i:u8) -> (out:u8)
                requires $i < 7,
                ensures out == 1u8 << $i,
            $bit
            spec fn choose_slot($b:u8) -> (u8,u8) $pick
            fn select($b:u8) -> (out:(u8,u8))
                requires 0 < $b < 128,
                ensures out == choose_slot($b),
            $pick
        }
    }
}
box_steps!(check_box);

verus! {
proof fn selection(bits:u8)
    requires 0 < bits < 128,
    ensures
        choose_slot(bits).0 < 7,
        forall|j:u8| j<choose_slot(bits).0 ==> #[trigger] (bits >> j) & 1u8==0u8,
        choose_slot(bits).1 < bits,
        choose_slot(bits).1 & (1u8 << choose_slot(bits).0) == 0,
        choose_slot(bits).1 | (1u8 << choose_slot(bits).0) == bits,
{
    vstd::std_specs::bits::axiom_u8_trailing_zeros(bits);
    let i = choose_slot(bits).0;
    assert(i<8 && (bits >> i)&1u8==1u8 && bits << sub(8u8,i)==0u8);
    assert(i<7) by(bit_vector) requires bits<128,i<8,(bits>>i)&1u8==1u8;
    assert(bits & sub(bits,1u8)==bits & !(1u8<<i)) by(bit_vector)
        requires i<7,(bits>>i)&1u8==1u8,bits<<sub(8u8,i)==0u8;
    assert(bits & (1u8<<i)!=0u8) by(bit_vector) requires i<7,(bits>>i)&1u8==1u8;
    assert((bits & !(1u8 << i)) < bits) by(bit_vector)
      requires bits & (1u8 << i) != 0u8;
    assert((bits & !(1u8 << i)) & (1u8 << i) == 0u8) by(bit_vector);
    assert((bits & !(1u8 << i)) | (1u8 << i) == bits) by(bit_vector)
      requires bits & (1u8 << i) != 0u8;
}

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

macro_rules! check_mask {
    (fn reserve_mask($b:ident:u8) -> Option<(u8,u8)> $body:block) => {
        verus! {
            fn reserve_mask($b:u8) -> (out:Option<(u8,u8)>)
                ensures out.is_some() == (0 < $b < 128),
                    out.is_some() ==> out.unwrap() == choose_slot($b),
            $body
        }
    };
}
mask_steps!(check_mask);
