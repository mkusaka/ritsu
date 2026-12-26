// A single-sided endpoint owns its group directly. A cloneable endpoint
// owns a group credit. In either case the final side drop invokes the
// same queue transition. Arc itself and correct last-drop invocation
// are trusted. Operations are serialized at their respective mutex cuts.
include!("delivery.rs");
use vstd::atomic::PAtomicUsize;

verus! {
enum Action<T>{
    CloneSender,
    CloneReceiver,
    DropSender,
    DropReceiver,
    SealSender,
    DrainReceiver,
    Close,
    Send(T),
    Receive,
}

// Actions are popped from the tail. Every finite ordering can be supplied.
// Inapplicable requests stutter. A dropped last reader owns the complete
// undelivered suffix, even if the sender had previously sealed the FIFO.
fn endpoint_history<T>(mut actions:Vec<Action<T>>,limit:usize,one_sender:bool,one_receiver:bool)
    requires limit>0,one_sender ==> one_receiver,
{
    let (senders,Tracked(mut tx_rights))=PAtomicUsize::new(1);
    let (receivers,Tracked(mut rx_rights))=PAtomicUsize::new(1);
    let mut tx=1usize;
    let mut rx=1usize;
    let mut retiring_tx=false;
    let mut retiring_rx=false;
    let mut fifo=VecDeque::new();
    let mut closed=false;
    let ghost mut accepted=Seq::<T>::empty();
    let ghost mut delivered=Seq::<T>::empty();
    let ghost mut discarded=Seq::<T>::empty();
    while actions.len()>0
        invariant
            tx_rights.id()==senders.id(),rx_rights.id()==receivers.id(),
            tx_rights.value()==tx,rx_rights.value()==rx,
            one_sender ==> tx<=1,one_receiver ==> rx<=1,
            retiring_tx ==> tx==0,retiring_rx ==> rx==0,
            tx==0 && !retiring_tx ==> closed,
            rx==0 && !retiring_rx ==> closed && fifo@.len()==0,
            rx>0 || retiring_rx ==> discarded.len()==0,
            fifo@.len()<=limit,limit>0,
            accepted == delivered + fifo@ + discarded,
        decreases actions.len(),
    {
        let action=actions.pop().unwrap();
        match action {
            Action::CloneSender=>{
                if !one_sender && tx>0 && tx<usize::MAX {
                    let _=senders.fetch_add(Tracked(&mut tx_rights),1);
                    tx+=1;
                }
            }
            Action::CloneReceiver=>{
                if !one_receiver && rx>0 && rx<usize::MAX {
                    let _=receivers.fetch_add(Tracked(&mut rx_rights),1);
                    rx+=1;
                }
            }
            Action::DropSender=>{
                if tx>0 {
                    let prior=senders.fetch_sub(Tracked(&mut tx_rights),1);
                    tx-=1;
                    retiring_tx=prior==1;
                }
            }
            Action::SealSender=>{
                if retiring_tx {
                    let (_,retired)=payload_transfer::close_fifo(&mut fifo,&mut closed,false);
                    assert(retired.is_none() && tx==0);
                    retiring_tx=false;
                }
            }
            Action::DropReceiver=>{
                if rx>0 {
                    let prior=receivers.fetch_sub(Tracked(&mut rx_rights),1);
                    rx-=1;
                    retiring_rx=prior==1;
                }
            }
            Action::DrainReceiver=>{
                if retiring_rx {
                    let (_,retired)=payload_transfer::close_fifo(&mut fifo,&mut closed,true);
                    let batch=retired.unwrap();
                    assert(rx==0);
                    proof {
                        discarded=batch@;
                        assert(accepted =~= delivered + fifo@ + discarded);
                    }
                    retiring_rx=false;
                }
            }
            Action::Close=>{
                let (_,retired)=payload_transfer::close_fifo(&mut fifo,&mut closed,false);
                assert(retired.is_none());
            }
            Action::Send(value)=>{
                if tx>0 && (closed || fifo.len()<limit) {
                    let result=payload_transfer::send(&mut fifo,closed,limit,value);
                    if !closed {
                        assert(rx>0 || retiring_rx);
                        assert(result.is_ok());
                        proof {
                            accepted=accepted.push(value);
                            assert(accepted =~= delivered + fifo@ + discarded);
                        }
                    } else {
                        assert(result==Err::<(),T>(value));
                    }
                }
            }
            Action::Receive=>{
                if rx>0 && (closed || fifo.len()>0) {
                    let result=payload_transfer::receive(&mut fifo,closed);
                    if let Some(value)=result {
                        proof {
                            delivered=delivered.push(value);
                            assert(accepted =~= delivered + fifo@ + discarded);
                        }
                    }
                }
            }
        }
    }
    assert(accepted.len()==delivered.len()+fifo@.len()+discarded.len());
    // A finite trace can end before either destructor gets the mutex.
    // Complete both outstanding obligations, in the order chosen here.
    if retiring_tx {
        let (_,retired)=payload_transfer::close_fifo(&mut fifo,&mut closed,false);
        assert(retired.is_none());
    }
    if retiring_rx {
        let (_,retired)=payload_transfer::close_fifo(&mut fifo,&mut closed,true);
        let batch=retired.unwrap();
        proof {discarded=batch@;}
    }
    if tx==0 || rx==0 {assert(closed);}
    if rx==0 {
        assert(fifo@.len()==0);
        assert(accepted =~= delivered + discarded);
    }
}
}
