macro_rules! checked_claim {
    (fn claim_completion<T>($s:ident: &mut Option<T>, $e:ident: u64, $r:ident: u64) -> Option<T> $body:block) => {
        verus! {
            pub(crate) fn claim_completion<T>($s: &mut Option<T>, $e: u64, $r: u64) -> (out: Option<T>)
                ensures
                    $e == $r ==> out == *old($s) && final($s).is_none(),
                    $e != $r ==> out.is_none() && *final($s) == *old($s),
            $body
        }
    }
}
ring_steps!(checked_claim);
macro_rules! checked_recovery {
    (fn consumed_prefix($n:ident: usize, $p:ident: usize) -> usize $cut:block
     fn withdraw<T>($s:ident: &mut Option<T>, $i:ident: usize, $k:ident: usize) -> Option<T> $take:block) => {
        verus! {
            fn consumed_prefix($n:usize, $p:usize) -> (out:usize)
                ensures out <= $n,
                    $p <= $n ==> out + $p == $n,
                    $p > $n ==> out == $n,
            $cut
            pub(crate) fn withdraw<T>($s:&mut Option<T>, $i:usize, $k:usize) -> (out:Option<T>)
                ensures
                    $i >= $k ==> out == *old($s) && final($s).is_none(),
                    $i < $k ==> out.is_none() && *final($s) == *old($s),
            $take
        }
    }
}
recovery_steps!(checked_recovery);
macro_rules! checked_fence {
    (fn can_fence($n:ident: usize, $k:ident: usize, $p:ident: usize) -> bool $arm:block
     fn witnessed($a:ident: bool, $t:ident: u64, $r:ident: i32) -> bool $ack:block
     fn after_drain<T>($s:ident: &mut Option<T>, $c:ident: bool) -> Option<T> $take:block) => {
        verus! {
            fn can_fence($n:usize, $k:usize, $p:usize) -> (ok:bool)
                ensures ok <==> $k == $n && $p == 0,
            $arm
            pub(crate) fn witnessed($a:bool, $t:u64, $r:i32) -> (ok:bool)
                ensures ok <==> $a && $t == u64::MAX && $r == 0,
            $ack
            pub(crate) fn after_drain<T>($s:&mut Option<T>, $c:bool) -> (out:Option<T>)
                ensures
                    $c ==> out == *old($s) && final($s).is_none(),
                    !$c ==> out.is_none() && *final($s) == *old($s),
            $take
        }
    }
}
fence_steps!(checked_fence);
verus! {
// Arbitrary history of normal CQEs, wrong tokens and failed markers.
// Kernel assumption: an acknowledged IO_DRAIN orders the consumed prefix.
spec fn matches_data_or_drain(e:(u64,i32), id:u64,pending:usize,submitted:bool)->bool {
    e.0 == id || (pending == 0 && submitted && e == (u64::MAX,0i32))
}
spec fn terminal(events:Seq<(u64,i32)>, id:u64,pending:usize,submitted:bool)->bool {
    exists|j:int| 0<=j<events.len() && matches_data_or_drain(#[trigger] events[j],id,pending,submitted)
}
// Err retains ownership with the reaper. Only Ok may be reclaimed.
fn drain_history<T>(v:T, n:usize, pending:usize, id:u64, submitted:bool,
                    events:Vec<(u64,i32)>) -> (out:Result<T,T>)
    requires id < u64::MAX, id % 256 < n <= 256,
    ensures
        out == Ok::<T,T>(v) || out == Err::<T,T>(v),
        out.is_ok() <==> terminal(events@,id,pending,submitted),
{
    let k = consumed_prefix(n,pending);
    let armed = can_fence(n,k,pending) && submitted;
    let mut slot = Some(v);
    let mut i = 0usize;
    while i < events.len()
        invariant
            slot == Some(v), i <= events@.len(), id < u64::MAX, id % 256 < n <= 256,
            armed == (pending == 0 && submitted),
            forall|j:int| 0 <= j < i ==> !matches_data_or_drain(#[trigger] events@[j],id,pending,submitted),
        decreases events.len() - i,
    {
        let (token,rc) = events[i];
        let ack = witnessed(armed,token,rc);
        let value = if ack {
            after_drain(&mut slot,ack)
        } else {
            claim_completion(&mut slot,id,token)
        };
        if value.is_some() {
            assert(events@[i as int].0 == id || events@[i as int] == (u64::MAX,0i32));
            assert(slot.is_none());
            let duplicate = after_drain(&mut slot,true);
            assert(duplicate.is_none());
            assert(terminal(events@,id,pending,submitted));
            return Ok(value.unwrap());
        }
        assert(!matches_data_or_drain(events@[i as int],id,pending,submitted));
        i += 1;
    }
    Err(slot.unwrap())
}
}

macro_rules! generation {
    (fn data_tag($e:ident:u64,$i:ident:usize)->Option<u64> $tag:block
     fn data_index($t:ident:u64)->usize $index:block) => {
        verus! {
            fn data_tag($e:u64,$i:usize)->(out:Option<u64>)
                ensures out.is_some() <==> $e < u64::MAX / 256 && $i < 256,
                    out.is_some() ==> out.unwrap() == $e * 256 + $i && out.unwrap() < u64::MAX,
            $tag
            fn data_index($t:u64)->(out:usize)
                ensures out == $t % 256, out<256,
            $index
        }
    }
}
generation_steps!(generation);

verus! {
spec fn consumed_prefix_spec(n:usize,pending:usize)->int {
    if pending>n {n as int} else {n-pending}
}
}

macro_rules! checked_marker {
    ($enum:item
     fn replacement_due($a:ident:bool,$c:ident:&mut u8)->bool $due:block
     fn backup_step<F:FnOnce(Marker)->Marker>($first:ident:Marker,$prev:ident:Marker,
        $left:ident:&mut u8,$issue:ident:F)->Marker $backup:block
     fn advance_marker<F:FnOnce()->usize>($prior:ident:Marker,$before:ident:usize,$run:ident:F)->Marker $step:block
     fn marker_state($m:ident:Marker,$n:ident:usize)->Marker $body:block) => {
        verus! {
            $enum
            fn replacement_due($a:bool,$c:&mut u8)->(out:bool)
                ensures out==($a && *old($c)==1),
                    *final($c)==if $a && *old($c)>0 {*old($c)-1} else {*old($c) as int},
                    out ==> *final($c)==0,
            $due
            fn backup_step<F:FnOnce(Marker)->Marker>($first:Marker,$prev:Marker,$left:&mut u8,$issue:F)->(out:Marker)
                requires $prev!=Marker::Absent ==> $first==Marker::Armed && *old($left)==0,
                    $first==Marker::Armed && *old($left)==1 ==> $issue.requires((Marker::Absent,)),
                    $prev==Marker::Queued ==> $issue.requires((Marker::Queued,)),
                ensures *final($left)==if $first==Marker::Armed && *old($left)>0 {*old($left)-1} else {*old($left) as int},
                    out!=Marker::Absent ==> $first==Marker::Armed && *final($left)==0,
                    if $first==Marker::Armed && *old($left)==1 {
                        $issue.ensures((Marker::Absent,),out)
                    } else if $prev==Marker::Queued {
                        $issue.ensures((Marker::Queued,),out)
                    } else {out==$prev},
            $backup
            fn advance_marker<F:FnOnce()->usize>($prior:Marker,$before:usize,$run:F)->(out:Marker)
                requires $prior==Marker::Queued && $before==1 ==> $run.requires(()),
                ensures
                    $prior==Marker::Absent ==> out==Marker::Absent,
                    $prior==Marker::Armed ==> out==Marker::Armed,
                    $prior==Marker::Queued && $before==0 ==> out==Marker::Armed,
                    $prior==Marker::Queued && $before>1 ==> out==Marker::Absent,
                    $prior==Marker::Queued && $before==1 ==> exists|depth:usize|
                        #[trigger] $run.ensures((),depth) && (out==Marker::Armed <==> depth==0)
                        && (out==Marker::Queued <==> depth==1),
            $step
            fn marker_state($m:Marker,$n:usize)->(out:Marker)
                ensures (out==Marker::Armed) == ($m==Marker::Armed || ($m==Marker::Queued && $n==0)),
                    (out==Marker::Queued) == ($m==Marker::Queued && $n==1),
                    $m==Marker::Absent ==> out==Marker::Absent,
            $body
        }
    }
}
marker_steps!(checked_marker);

macro_rules! checked_stage {
    (fn stage_one<T,F:FnOnce(u64)->Option<T>>($b:ident:&mut Vec<Option<T>>,$e:ident:u64,$p:ident:F)->bool $body:block) => {
        verus! {
            fn stage_one<T,F:FnOnce(u64)->Option<T>>($b:&mut Vec<Option<T>>,$e:u64,$p:F)->(ok:bool)
                requires $e < u64::MAX / 256 && old($b).len()<256 ==>
                    $p.requires(((($e*256+old($b).len()) as u64),)),
                ensures
                    ok <==> $e < u64::MAX / 256 && old($b).len()<256,
                    !ok ==> final($b)@==old($b)@,
                    ok ==> {
                        let tag=($e*256+old($b).len()) as u64;
                        let n=old($b).len() as int;
                        ||| final($b)@==old($b)@ && $p.ensures((tag,),None)
                        ||| final($b).len()==n+1 && final($b)@[n].is_some()
                            && final($b)@==old($b)@.push(final($b)@[n])
                            && $p.ensures((tag,),final($b)@[n])
                    },
            $body
        }
    }
}
stage_steps!(checked_stage);
