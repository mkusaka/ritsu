include!("index.rs");
include!("../src/packed_steps.rs");
macro_rules! packed_checked {
    (fn push_word($w:ident:u64,$v:ident:u8,$l:ident:bool)->(u64,bool) $push:block
     fn pop_word($u:ident:u64)->(u64,Option<u8>) $pop:block) => {
        verus! {
            fn push_word($w:u64,$v:u8,$l:bool)->(out:(u64,bool))
                ensures out.1==($w>>56 < 7 && $v<128),
                    !out.1 ==> out.0==$w,
                    out.1 ==> out.0==stamp($w,if $l {($v+128) as u8} else {$v}),
            $push
            fn pop_word($u:u64)->(out:(u64,Option<u8>))
                ensures out.1.is_none()==($u>>56==0 || $u>>56==8),
                    out.1.is_none() ==> out.0==$u,
                    out.1.is_some() ==> out.0==shift($u) && out.1==Some(($u&127) as u8),
            $pop
        }
    }
}
verus! {
spec fn stamp(w:u64,t:u8)->u64 {
    let n=w>>56;
    let offset=(n*8) as u64;
    (w & 0x00ff_ffff_ffff_ffff & !(255u64<<offset)) | ((t as u64)<<offset) |
        (((n+1) as u64)<<56)
}
spec fn shift(w:u64)->u64 {
    ((w>>8)&0x0000_ffff_ffff_ffff) | (((((w>>56) as int)-1) as u64)<<56)
}
}
packed_steps!(packed_checked);
verus! {
spec fn lane(w:u64,k:u64)->u8 { ((w>>((k*8) as u64)) & 255) as u8 }
proof fn unpack(w:u64,k:u64)
    requires k<8,
    ensures lane(w,k)==spec_u64_to_le_bytes(w)[k as int],
{
    spec_u64_to_le_bytes_to_open(w);
    assert((w>>0)==w) by(bit_vector);
    if k==0 { assert(lane(w,k)==((w>>0)&255) as u8); }
    if k==1 { assert(lane(w,k)==((w>>8)&255) as u8); }
    if k==2 { assert(lane(w,k)==((w>>16)&255) as u8); }
    if k==3 { assert(lane(w,k)==((w>>24)&255) as u8); }
    if k==4 { assert(lane(w,k)==((w>>32)&255) as u8); }
    if k==5 { assert(lane(w,k)==((w>>40)&255) as u8); }
    if k==6 { assert(lane(w,k)==((w>>48)&255) as u8); }
    if k==7 { assert(lane(w,k)==((w>>56)&255) as u8); }
}
proof fn stamp_bit(w:u64,t:u8,k:u64)
    requires w>>56<7,k<7,
    ensures lane(stamp(w,t),k)==if k==w>>56 {t} else {lane(w,k)},
        stamp(w,t)>>56==(w>>56)+1,
{
    let new=stamp(w,t);
    let n=w>>56;
    let offset=(n*8) as u64;
    assert(
        (((new>>(k*8)) & 255) as u8)==if k==n {t} else {((w>>(k*8)) & 255) as u8}
        && new>>56==n+1
    ) by(bit_vector)
        requires n==w>>56, n<7u64, k<7u64,offset==n*8,
            new==(w & 0x00ff_ffff_ffff_ffffu64 & !(255u64<<offset)) |
                ((t as u64)<<offset) | (((n+1) as u64)<<56);
}
proof fn shift_bit(w:u64,k:u64)
    requires w>>56>0,k<7,
    ensures lane(shift(w),k)==if k==6 {0u8} else {lane(w,(k+1) as u64)},
        shift(w)>>56==(w>>56)-1,
{
    let new=shift(w);
    let n=w>>56;
    assert(
        (((new>>(k*8)) & 255) as u8)==if k==6 {0u8} else {((w>>((k+1)*8)) & 255) as u8}
        && new>>56==n-1
    ) by(bit_vector)
        requires n==w>>56, n>0u64,k<7u64,
            new==((w>>8)&0x0000_ffff_ffff_ffffu64)|(((n-1) as u64)<<56);
}
}

verus! {
proof fn header(w:u64)
    ensures (w>>56)==spec_u64_to_le_bytes(w)[7] as u64,
        spec_u64_to_le_bytes(w).len()==8,
{
    unpack(w,7);
    spec_u64_to_le_bytes_to_open(w);
    assert((w>>56)==(((w>>56)&255) as u8) as u64) by(bit_vector);
}

fn offer_equivalent(b:[u8;8],id:u8,local:bool)->(out:([u8;8],bool,u64))
    requires valid(b),
    ensures valid(out.0), closed(out.0)==closed(b),
        out.2==spec_u64_from_le_bytes(out.0@),
        out.1==(!closed(b) && id<128 && len(b)<7),
        out.1 ==> out.2==stamp(spec_u64_from_le_bytes(b@),if local {(id+128) as u8} else {id}),
        !out.1 ==> out.0==b,
        out.1 ==> contents(out.0)==contents(b).push(if local {(id+128) as u8} else {id}),
        out.1 ==> len(out.0)==len(b)+1,
{
    let word=u64_from_le_bytes(&b);
    let reference=offer(b,id,local);
    let fast=push_word(word,id,local);
    proof {
        word_roundtrip(word,b);
        header(word);
        assert(reference.1==fast.1);
        if fast.1 {
            let t=if local {(id+128) as u8} else {id};
            assert(fast.0==stamp(word,t));
            header(fast.0);
            stamp_bit(word,t,0);
            assert(spec_u64_to_le_bytes(fast.0) =~= reference.0@) by {
                word_roundtrip(fast.0,reference.0);
                assert forall|i:int| 0<=i<8 implies #[trigger] spec_u64_to_le_bytes(fast.0)[i]==reference.0@[i] by {
                    if i<7 {
                        let k=i as u64;
                        unpack(word,k);
                        unpack(fast.0,k);
                        stamp_bit(word,t,k);
                    }
                }
            }
        }
        word_roundtrip(fast.0,reference.0);
        assert(fast.0==spec_u64_from_le_bytes(reference.0@));
    }
    (reference.0,fast.1,fast.0)
}
}

verus! {
fn owner_equivalent(b:[u8;8])->(out:([u8;8],Option<u8>,u64))
    requires valid(b),
    ensures valid(out.0), closed(out.0)==closed(b),
        out.2==spec_u64_from_le_bytes(out.0@),
        out.1.is_none()==(len(b)==0),
        out.1.is_some() ==> out.2==shift(spec_u64_from_le_bytes(b@)),
        out.1.is_none() ==> out.0==b,
        out.1.is_some() ==> contents(b)==seq![b[0]]+contents(out.0)
            && out.1.unwrap()<128
            && (b[0]==out.1.unwrap() || b[0]==out.1.unwrap()+128),
{
    let word=u64_from_le_bytes(&b);
    let reference=owner(b);
    let fast=pop_word(word);
    proof {
        word_roundtrip(word,b);
        header(word);
        assert(reference.1.is_none()==fast.1.is_none());
        if fast.1.is_some() {
            unpack(word,0);
            assert((word>>0)==word) by(bit_vector);
            assert(((word&255) as u8)==b[0]);
            header(fast.0);
            shift_bit(word,0);
            let v=reference.1.unwrap();
            assert(((word&127) as u8)==v) by(bit_vector)
                requires v<128u8,
                    ((word&255) as u8)==v || ((word&255) as u8)==v+128;
            assert(spec_u64_to_le_bytes(fast.0) =~= reference.0@) by {
                assert forall|i:int| 0<=i<8 implies #[trigger] spec_u64_to_le_bytes(fast.0)[i]==reference.0@[i] by {
                    if i<7 {
                        let k=i as u64;
                        unpack(word,(k+1) as u64);
                        unpack(fast.0,k);
                        shift_bit(word,k);
                        if i<6 {assert(reference.0@[i]==b@[i+1]);}
                    }
                }
            }
        }
        word_roundtrip(fast.0,reference.0);
        assert(fast.0==spec_u64_from_le_bytes(reference.0@));
        assert(fast.1==reference.1);
    }
    (reference.0,fast.1,fast.0)
}
}

include!("../src/oldest_steps.rs");
verus! {
spec fn oldest_chosen(b:[u8;8],i:usize)->bool {
    !closed(b) && i<len(b) && b[i as int]<128 &&
        forall|k:int|0<=k<i ==> #[trigger] b[k]>=128
}
spec fn selected(b:[u8;8],i:usize,oldest:bool)->bool {
    if oldest {oldest_chosen(b,i)} else {chosen(b,i)}
}
}
macro_rules! check_oldest {
    (fn oldest_movable($b:ident:[u8;8])->Option<usize> $body:block) => {
        verus! {
            fn oldest_movable($b:[u8;8])->(out:Option<usize>)
                requires valid($b),
                ensures match out {Some(i)=>oldest_chosen($b,i),None=>blocked($b)},
            $body
        }
    }
}
oldest_steps!(check_oldest);

include!("../src/splice_steps.rs");
verus! {
spec fn spliced(w:u64,i:usize)->u64 {
    let lower=((1u64 << (i*8) as usize)-1) as u64;
    (w & lower) | ((w>>8)&0x0000_ffff_ffff_ffff & !lower) | ((((w>>56)-1) as u64)<<56)
}
proof fn splice_bit(w:u64,i:usize,k:u64)
    requires w>>56>0, i<7, k<7,
    ensures lane(spliced(w,i),k)==if k==6 {0u8} else if k<i {lane(w,k)} else {lane(w,(k+1) as u64)},
        spliced(w,i)>>56==(w>>56)-1,
{
    let new=spliced(w,i);
    let n=w>>56;
    let lower=((1u64 << (i*8) as usize)-1) as u64;
    assert(
        (((new>>(k*8)) & 255) as u8)==if k==6 {0u8} else if k<i {((w>>(k*8)) & 255) as u8} else {((w>>((k+1)*8)) & 255) as u8}
        && new>>56==n-1
    ) by(bit_vector)
        requires n==w>>56, n>0u64,k<7u64,i<7usize,
            lower==((1u64<<(i*8))-1) as u64,
            new==(w&lower)|((w>>8)&0x0000_ffff_ffff_ffffu64&!lower)|(((n-1) as u64)<<56);
}
}
macro_rules! splice_checked {
    (fn steal_word($w:ident:u64,$b:ident:[u8;8],$o:ident:bool)->(u64,Option<u8>) $steal:block) => {
        verus! {
            fn steal_word($w:u64,$b:[u8;8],$o:bool)->(out:(u64,Option<u8>))
                requires valid($b), spec_u64_to_le_bytes($w)==$b@,
                ensures
                    if out.1.is_none() {blocked($b) && out.0==$w}
                    else {exists |i:usize| #[trigger] selected($b,i,$o)
                        && out.1==Some($b[i as int]) && out.0==spliced($w,i)},
            {
                proof {
                    header($w);
                    assert forall |i:usize| $o && #[trigger] oldest_chosen($b,i)
                        implies selected($b,i,$o) by {}
                    assert forall |i:usize| !$o && #[trigger] chosen($b,i)
                        implies selected($b,i,$o) by {}
                    assert forall |i:usize| selected($b,i,$o) implies (1u64 << (i*8) as usize)>0 by {
                        assert((1u64 << (i*8))>0) by(bit_vector) requires i<7usize;
                    }
                }
                $steal
            }
        }
    };
}
splice_steps!(splice_checked);

verus! {
fn thief_equivalent(b:[u8;8])->(out:([u8;8],Option<u8>,u64))
    requires valid(b),
    ensures valid(out.0), closed(out.0)==closed(b),
        out.2==spec_u64_from_le_bytes(out.0@),
        out.1.is_none() ==> out.0==b && blocked(b),
        out.1.is_some() ==> exists|i:usize| #[trigger] chosen(b,i)
            && out.1==Some(b[i as int]) && contents(out.0)==contents(b).remove(i as int),
{
    let word=u64_from_le_bytes(&b);
    proof { word_roundtrip(word,b); }
    let reference=thief(b);
    let fast=steal_word(word,b,false);
    proof {
        header(word);
        if fast.1.is_some() {
            let i=choose |i:usize| #[trigger] selected(b,i,false)
                && fast.1==Some(b[i as int]) && fast.0==spliced(word,i);
            assert(!blocked(b));
            assert(reference.1.is_some());
            let j=choose |j:usize| #[trigger] chosen(b,j)
                && reference.1==Some(b[j as int])
                && reference.0[7]+1==b[7] && reference.0[6]==0
                && (forall|k:int| 0<=k<6 ==> #[trigger] reference.0[k]==b[if k<j {k} else {k+1}])
                && contents(reference.0)==contents(b).remove(j as int);
            assert(i==j);
            header(fast.0);
            splice_bit(word,i,0);
            assert(spec_u64_to_le_bytes(fast.0) =~= reference.0@) by {
                assert forall|k:int| 0<=k<8 implies #[trigger] spec_u64_to_le_bytes(fast.0)[k]==reference.0@[k] by {
                    if k<7 {
                        unpack(word,k as u64);
                        unpack(word,(k+1) as u64);
                        unpack(fast.0,k as u64);
                        splice_bit(word,i,k as u64);
                    }
                }
            }
        } else if reference.1.is_some() {
            let i=choose |i:usize| chosen(b,i);
            assert(false);
        }
        word_roundtrip(fast.0,reference.0);
        assert(fast.0==spec_u64_from_le_bytes(reference.0@));
        assert(fast.1==reference.1);
    }
    (reference.0,fast.1,fast.0)
}
}

verus! {
// The oldest policy uses the same packed splice, but no array reference
// implementation is needed. Recover the abstract suffix from the bits.
fn oldest_equivalent(b:[u8;8])->(out:([u8;8],Option<u8>,u64))
    requires valid(b),
    ensures valid(out.0),closed(out.0)==closed(b),
        out.2==spec_u64_from_le_bytes(out.0@),
        out.1.is_none() ==> out.0==b && blocked(b),
        out.1.is_some() ==> exists|i:usize| #[trigger] oldest_chosen(b,i)
            && out.1==Some(b[i as int]) && contents(out.0)==contents(b).remove(i as int),
{
    let word=u64_from_le_bytes(&b);
    proof {word_roundtrip(word,b);header(word);}
    let (next,result)=steal_word(word,b,true);
    if result.is_none() {return (b,None,next);}
    let v=u64_to_le_bytes(next);
    let after=[v[0],v[1],v[2],v[3],v[4],v[5],v[6],v[7]];
    proof {
        let i=choose |i:usize| #[trigger] selected(b,i,true)
            && result==Some(b[i as int]) && next==spliced(word,i);
        assert(oldest_chosen(b,i));
        header(next);
        splice_bit(word,i,0);
        assert(after@ =~= v@);
        word_roundtrip(next,after);
        assert(after[7]+1==b[7]);
        contents(b).remove_ensures(i as int);
        assert(contents(after) =~= contents(b).remove(i as int)) by {
            assert forall |k:int|0<=k<len(after) implies
                #[trigger] contents(after)[k]==contents(b).remove(i as int)[k] by {
                unpack(next,k as u64);
                unpack(word,k as u64);
                unpack(word,(k+1) as u64);
                splice_bit(word,i,k as u64);
                if k<i {assert(after[k]==b[k]);} else {assert(after[k]==b[k+1]);}
            }
        }
    }
    (after,result,next)
}
}
