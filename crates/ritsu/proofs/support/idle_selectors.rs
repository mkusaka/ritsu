include!("../../src/runtime/idle_steps.rs");
macro_rules! checked_idle {
    ($a:item $b:item $c:item
     fn registration($f:ident:bool)->u8 $state:block
     fn interested($s:ident:u8,$t:ident:bool)->bool $wake:block
     fn refresh_capacity($o:ident:bool,$n:ident:bool)->bool $retry:block
     fn scan_peers($r:ident:bool,$i:ident:u8)->bool $scan:block
     fn prefer_peer($idle:ident:bool,$turn:ident:u8,$busy:ident:bool,$warm:ident:bool)->bool $priority:block
     fn scan_local($full:ident:bool,$draining:ident:bool,$hint:ident:bool)->bool $local:block
     fn next_turn($j:ident:u8)->u8 $next:block) => {
        verus! {
            $a $b $c
            fn registration($f:bool)->(out:u8)
                ensures out==(if $f {1u8} else {2u8}),
            $state
            fn interested($s:u8,$t:bool)->(out:bool)
                ensures out==(if $t {$s==1} else {$s!=0}),
            $wake
            fn refresh_capacity($o:bool,$n:bool)->(out:bool)
                ensures out==(!$o && $n),
            $retry
            fn scan_peers($r:bool,$i:u8)->(out:bool)
                ensures out==($r || $i==0),
            $scan
            fn prefer_peer($idle:bool,$turn:u8,$busy:bool,$warm:bool)->(out:bool)
                ensures out==(!$idle && $turn==1 && $busy && $warm),
            $priority
            fn scan_local($full:bool,$draining:bool,$hint:bool)->(out:bool)
                ensures out==($full || $draining || $hint),
            $local
            fn next_turn($j:u8)->(out:u8)
                requires $j<32,
                ensures out<32, out==(if $j==31 {0int} else {$j+1}),
            $next
        }
    }
}
idle_steps!(checked_idle);
