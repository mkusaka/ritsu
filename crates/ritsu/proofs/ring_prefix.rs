// Linearize at the status mutex. Recovery publishes its initial report
// before normal exit. A missing report at exit means no recovery.
include!("ring_budget.rs");

verus! {
#[derive(Copy,Clone)]
enum Cut { Observe(usize), Exit, Unwind }

spec fn remaining(report:Option<usize>)->nat {
    match report { None=>0,Some(n)=>n as nat }
}

fn prefix(slots:usize,capacity:usize,trace:&Vec<Cut>)
    ->(out:(usize,usize,bool,Option<usize>,bool))
    requires 0<slots<=capacity,
    ensures out.0<=trace.len(),
        out.1==if out.2 && remaining(out.3)==0 {capacity as int} else {capacity-slots},
        out.4==(out.2 && remaining(out.3)==0),
{
    let mut available=capacity;
    let ok=take_slots(&mut available,slots);
    assert(ok);
    let mut charge=Some(slots);
    let mut exited=false;
    let mut failed=false;
    let mut report=None::<usize>;
    let mut refunded=false;
    let mut i=0usize;
    while i<trace.len()
        invariant i<=trace.len(),0<slots<=capacity,!(failed && exited),
            refunded==(exited && remaining(report)==0),
            charge==if refunded {None} else {Some(slots)},
            available==if refunded {capacity as int} else {capacity-slots},
        decreases trace.len()-i,
    {
        match trace[i] {
            Cut::Observe(n)=>{
                if n>slots {break;}
                match report {
                    Some(last)=>{if n>last {break;}},
                    None=>{if exited {break;}},
                }
                report=Some(n);
            },
            Cut::Exit=>{
                if failed || exited {break;}
                exited=true;
            },
            Cut::Unwind=>{
                if failed || exited {break;}
                failed=true;
                i+=1;
                continue;
            },
        }
        let prior=available;
        let observed=if cfg!(forget_report_control) && exited {None} else {report};
        let update=settle_charge(&mut charge,exited,observed,move |n:usize|->(v:usize)
            requires prior+n<=usize::MAX,
            ensures v==prior+n,
        {
            let mut after=prior;
            refund_slots(&mut after,n);
            after
        });
        if let Some(next)=update {
            assert(!refunded);
            assert(next==capacity);
            refunded=true;
            available=next;
        }
        assert(refunded==(exited && remaining(report)==0));
        i+=1;
    }
    (i,available,exited,report,refunded)
}
}
