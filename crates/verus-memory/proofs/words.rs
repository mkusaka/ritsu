include!("packed.rs");
include!("../src/word_steps.rs");
macro_rules! check_words {
    (fn send_byte($w:ident:u64,$t:ident:u8)->u64 $send:block
     fn receive_byte($x:ident:u64)->u64 $recv:block
     fn close_word($y:ident:u64)->u64 $close:block) => {
        verus! {
            fn send_byte($w:u64,$t:u8)->(out:u64)
                ensures out==if $w>>56<7 {stamp($w,$t)} else {$w},
            {
                proof {
                    assert($t&127u8<128u8 && (if $t>=128u8 {($t&127u8)+128} else {($t&127u8) as int})==$t)
                        by(bit_vector);
                }
                $send
            }
            fn receive_byte($x:u64)->(out:u64)
                ensures out==if $x>>56==0 || $x>>56==8 {$x} else {shift($x)},
            $recv
            fn close_word($y:u64)->(out:u64)
                ensures out==$y | (1u64<<59),
            $close
        }
    };
}
word_steps!(check_words);

verus! {
spec fn enc(b:[u8;8])->u64 {spec_u64_from_le_bytes(b@)}
spec fn send_bits(w:u64,t:u8)->u64 { if w>>56<7 {stamp(w,t)} else {w} }
spec fn recv_bits(w:u64)->u64 { if w>>56==0 || w>>56==8 {w} else {shift(w)} }
fn fifo_equivalence(b:[u8;8],t:u8)->(out:([u8;8],[u8;8],[u8;8]))
    requires valid(b),
    ensures valid(out.0),valid(out.1),valid(out.2),
        enc(out.0)==send_bits(enc(b),t),enc(out.1)==recv_bits(enc(b)),
        enc(out.2)==enc(b) | (1u64<<59),
        b[7]<7 ==> out.0[7]==b[7]+1 && contents(out.0)==contents(b).push(t),
        b[7]<7 ==> out.0@==b@.update(b[7] as int,t).update(7,(b[7]+1) as u8),
        b[7]>=7 ==> out.0==b,
        len(b)>0 ==> out.1==[b[1],b[2],b[3],b[4],b[5],b[6],0u8,(b[7]-1) as u8],
        !closed(b) ==> out.2@==b@.update(7,(b[7]+8) as u8),
        closed(out.1)==closed(b),
        len(b)>0 ==> out.1[7]+1==b[7] && contents(b)==seq![b[0]]+contents(out.1),
        len(b)==0 ==> out.1==b,
        closed(out.2),contents(out.2)==contents(b),closed(b) ==> out.2==b,
{
    let w=u64_from_le_bytes(&b);
    let sent=send_byte(w,t);
    let recv=receive_byte(w);
    let closed_word=close_word(w);
    let added=append(b,t);
    let taken=remove(b);
    let sealed=seal(b);
    proof {
        word_roundtrip(w,b);
        header(w);
        header(sent);
        header(recv);
        header(closed_word);
        if b[7]<7 {
            stamp_bit(w,t,0);
            assert(spec_u64_to_le_bytes(sent) =~= added@) by {
                assert forall|i:int|0<=i<8 implies #[trigger] spec_u64_to_le_bytes(sent)[i]==added@[i] by {
                    if i<7 {
                        unpack(w,i as u64);
                        unpack(sent,i as u64);
                        stamp_bit(w,t,i as u64);
                    }
                }
            }
        }
        if len(b)>0 {
            shift_bit(w,0);
            assert(spec_u64_to_le_bytes(recv) =~= taken@) by {
                assert forall|i:int|0<=i<8 implies #[trigger] spec_u64_to_le_bytes(recv)[i]==taken@[i] by {
                    if i<7 {
                        unpack(w,(i+1) as u64);
                        unpack(recv,i as u64);
                        shift_bit(w,i as u64);
                        if i<6 {assert(taken@[i]==b@[i+1]);}
                    }
                }
            }
        }
        assert(closed_word>>56==(if w>>56<8 { (w>>56)+8 } else {(w>>56) as int})) by(bit_vector)
            requires closed_word==w | (1u64<<59), w>>56<16;
        assert(spec_u64_to_le_bytes(closed_word) =~= sealed@) by {
            assert forall|i:int|0<=i<8 implies #[trigger] spec_u64_to_le_bytes(closed_word)[i]==sealed@[i] by {
                if i<7 {
                    let k=i as u64;
                    unpack(w,k);
                    unpack(closed_word,k);
                    assert((closed_word>>(k*8))&255==(w>>(k*8))&255) by(bit_vector)
                        requires closed_word==w | (1u64<<59),k<7;
                }
            }
        }
        word_roundtrip(sent,added);
        word_roundtrip(recv,taken);
        word_roundtrip(closed_word,sealed);
        assert(sent==spec_u64_from_le_bytes(added@));
        assert(recv==spec_u64_from_le_bytes(taken@));
        assert(closed_word==spec_u64_from_le_bytes(sealed@));
    }
    (added,taken,sealed)
}
}
