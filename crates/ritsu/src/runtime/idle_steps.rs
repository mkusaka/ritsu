macro_rules! idle_steps {
    ($wrapper:ident) => {
        $wrapper! {
            const ACTIVE: u8 = 0;
            const AVAILABLE: u8 = 1;
            const FULL: u8 = 2;
            fn registration(available: bool) -> u8 {
                if available { AVAILABLE } else { FULL }
            }
            fn interested(seen: u8, thief: bool) -> bool {
                seen != ACTIVE && (!thief || seen == AVAILABLE)
            }
            fn refresh_capacity(before: bool, after: bool) -> bool {
                !before && after
            }
            fn scan_peers(armed: bool, turns: u8) -> bool {
                armed || turns == 0
            }
            fn prefer_peer(armed:bool,turns:u8,draining:bool,warm:bool)->bool {
                !armed && turns==1 && draining && warm
            }
            fn scan_local(full:bool,draining:bool,hinted:bool)->bool {
                full || draining || hinted
            }
            fn next_turn(turns: u8) -> u8 {
                (turns + 1) % 32
            }
        }
    };
}
