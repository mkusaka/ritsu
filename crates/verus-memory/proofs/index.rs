// One word stores every published ID, its steal eligibility and closure.
// Both the owner and thief acquire a ticket by replacing this entire word.
include!("partition.rs");
include!("support/index_steps.rs");
verus! {
spec fn chosen(b:[u8;8], i:usize)->bool {
    !closed(b) && i < len(b) && b[i as int] < 128 &&
        forall|j:int| i < j < len(b) ==> #[trigger] b[j] >= 128
}
spec fn blocked(b:[u8;8])->bool {
    closed(b) || forall|j:int| 0 <= j < len(b) ==> #[trigger] b[j] >= 128
}
}
macro_rules! checked_index {
    (fn offer($b:ident:[u8;8],$v:ident:u8,$l:ident:bool) -> ([u8;8],bool) $push:block
     fn owner($c:ident:[u8;8])->([u8;8],Option<u8>) $pop:block
     fn victim($d:ident:[u8;8])->Option<usize> $find:block
     fn thief($e:ident:[u8;8])->([u8;8],Option<u8>) $steal:block) => {
        verus! {
            fn offer($b:[u8;8],$v:u8,$l:bool)->(out:([u8;8],bool))
                requires valid($b),
                ensures valid(out.0), closed(out.0) == closed($b),
                    out.1 == ($v < 128 && !closed($b) && len($b) < 7),
                    !out.1 ==> out.0 == $b,
                    out.1 ==> out.0@ == $b@.update($b[7] as int,
                        if $l {($v+128) as u8} else {$v}).update(7,($b[7]+1) as u8),
                    out.1 ==> contents(out.0) == contents($b).push(
                        if $l { ($v+128) as u8 } else { $v }),
            $push
            fn owner($c:[u8;8])->(out:([u8;8],Option<u8>))
                requires valid($c),
                ensures valid(out.0), closed(out.0) == closed($c),
                    out.1.is_none() == (len($c)==0),
                    out.1.is_none() ==> out.0 == $c,
                    out.1.is_some() ==> out.0 == [$c[1],$c[2],$c[3],$c[4],$c[5],$c[6],0u8,($c[7]-1) as u8],
                    out.1.is_some() ==> contents($c) == seq![$c[0]] + contents(out.0)
                        && out.1.unwrap() < 128
                        && ($c[0] == out.1.unwrap() || $c[0] == out.1.unwrap()+128),
            $pop
            fn victim($d:[u8;8])->(out:Option<usize>)
                requires valid($d),
                ensures match out {
                    Some(i) => chosen($d,i),
                    None => blocked($d),
                },
            $find
            fn thief($e:[u8;8])->(out:([u8;8],Option<u8>))
                requires valid($e),
                ensures valid(out.0), closed(out.0) == closed($e),
                    out.1.is_none() ==> out.0 == $e && blocked($e),
                    out.1.is_some() ==> exists|i:usize| #[trigger] chosen($e,i)
                        && out.1 == Some($e[i as int])
                        && out.0[7] + 1 == $e[7] && out.0[6] == 0
                        && (forall|k:int| 0<=k<6 ==> #[trigger] out.0[k]==$e[if k<i {k} else {k+1}])
                        && contents(out.0) == contents($e).remove(i as int),
            $steal
        }
    }
}
index_steps!(checked_index);
