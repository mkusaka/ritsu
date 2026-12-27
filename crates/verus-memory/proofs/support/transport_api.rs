// Match the public forwarding bodies, including the selected FIFO
// methods. Changing the receiver, ticket index, release or query must
// change the projection too. The physical client uses exclusive SC
// permissions. The public result erases the returned slot index.
macro_rules! project_transport {
    (items
        impl<T> Default for $default:ident<T> {
            fn default() -> Self { Self::new() }
        }
        impl<T> $queue:ident<T> {
            $(#[$capdoc:meta])* pub const CAPACITY:usize=$capacity:expr;
            $(#[$newdoc:meta])* pub fn new()->Self { Self(Transport::new()) }
            $(#[$pushdoc:meta])* pub fn try_push(&self,value:$input:ty)->Result<(), $err:ty> {
                self.0.push(value,$movable:expr)
            }
            $(#[$localdoc:meta])* pub fn try_push_local(&self,value:$second:ty)->Result<(), $reject:ty> {
                self.0.push(value,$pinned:expr)
            }
            $(#[$popdoc:meta])* pub fn try_pop(&self)->Option<$head:ty> {
                self.0.fifo.try_pop().map(|i| self.0.release(i as usize))
            }
            $(#[$stealdoc:meta])* pub fn try_steal(&self)->Option<$tail:ty> {
                self.0.fifo.try_steal().map(|i| self.0.release(i as usize))
            }
            $(#[$olddoc:meta])* pub fn try_steal_oldest(&self)->Option<$first:ty> {
                self.0.fifo.try_steal_oldest().map(|i| self.0.release(i as usize))
            }
            $(#[$closedoc:meta])* pub fn close(&self)->bool {self.0.close()}
            $(#[$statusdoc:meta])* pub fn is_closed(&self)->bool {self.0.fifo.is_closed()}
            $(#[$lendoc:meta])* pub fn len(&self)->usize {self.0.fifo.len()}
            $(#[$emptydoc:meta])* pub fn is_empty(&self)->bool {self.0.fifo.is_empty()}
        }
    ) => {
        verus! {
        fn public_offer<T>(q:&mut Inline<T>,value:T,local:bool)->(out:Result<(),T>)
            requires ready(old(q)) || sealed_inline(old(q)),
            ensures ready(old(q)) ==> ready(final(q)),
                sealed_inline(old(q)) ==> sealed_inline(final(q)),
                out.is_ok()==(!closed(old(q).bytes@) && 0<old(q).bits@.value()<128),
                match out {
                    Err(v)=>v==value && final(q).bytes@==old(q).bytes@
                        && final(q).bits@.value()==old(q).bits@.value(),
                    Ok(())=>{
                        let id=choose_slot(old(q).bits@.value()).0;
                        id<7 && final(q).cells@[id as int].value()==Some(value)
                        && contents(final(q).bytes@)==contents(old(q).bytes@).push(
                            if local {(id+128) as u8} else {id})
                    },
                },
        {
            let capacity:usize=$capacity;
            assert(capacity==7);
            let private=if local {$pinned} else {$movable};
            assert(private==local);
            match insert(q,value,private) {
                Ok(_)=>Ok(()),
                Err(v)=>Err(v),
            }
        }

        fn public_claim<T>(q:&mut Inline<T>,thief:bool,oldest:bool)->(out:Option<T>)
            requires ready(old(q)) || sealed_inline(old(q)),oldest ==> thief,
            ensures ready(old(q)) ==> ready(final(q)),
                sealed_inline(old(q)) ==> sealed_inline(final(q)),
                match out {
                    None=>final(q).bytes@==old(q).bytes@
                        && if thief {blocked(old(q).bytes@)} else {len(old(q).bytes@)==0},
                    Some(v)=>exists|id:u8| id<7 &&
                        (#[trigger] old(q).cells@[id as int].value())==Some(v)
                        && final(q).cells@[id as int].value().is_none()
                        && final(q).bits@.value()==old(q).bits@.value()|(1u8<<id)
                        && if oldest {matched_oldest(old(q).bytes@,final(q).bytes@,id)}
                            else {matched(old(q).bytes@,final(q).bytes@,id,thief)},
                },
        {
            match extract(q,thief,oldest) {
                None=>None,
                Some((id,value))=>{
                    assert(old(q).cells@[id as int].value()==Some(value));
                    Some(value)
                },
            }
        }
        }
    };
}
transport_api!(emit project_transport, InlineQueue, T);
