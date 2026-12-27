"""Check that SC and weak queue cells use the native exchange and transfer sites.

This is a source guard, not a Rust parser or verifier. It maps Box ownership
to RawBox and checks the expressions against the separately verified
index_history root. No extra copy of the proof runs.
"""
import subprocess
from functools import lru_cache
from pathlib import Path

HERE = Path(__file__).resolve().parent


def check(compact, exact, ordered):
    # Most sites are immutable across mutants. Scope the cache to one
    # source run and key it by the entire string, including mutations.
    compact = lru_cache(maxsize=256)(compact)
    exact = lru_cache(maxsize=256)(exact)
    files = ("src/box_queue.rs", "src/box_extract.rs", "src/queue_orders.rs",
             "proofs/index_history.rs", "irc11/box_physical.rs", "proofs/index_retry.rs",
             "irc11/transport.rs", "src/transport_api.rs", "irc11/box_address.rs",
             "proofs/support/mask_atomic.rs", "src/transport_close.rs",
             "proofs/support/fifo_atomic.rs")
    sources = [(HERE / path).read_text() for path in files]

    def require(text, fragment):
        if compact(text).count(compact(fragment)) != 1:
            raise ValueError(f"review BoxQueue projection: {fragment}")

    def project(native, swaps, orders, root, weak, retry, parameters, api, address, mask_ops, transfer, fifo_ops):
        cell = native.split("impl<T> Cell<T>", 1)[1].split("pub struct IndexQueue", 1)[0]
        adapter = native.split("impl<T> Transfer for Cell<T>", 1)[1]
        transport = native.split("impl<C: Transfer> Transport<C>", 1)[1]
        if "unsafeimpl" in compact(native):
            raise ValueError("review BoxQueue auto traits")
        require(native, "value:AtomicPtr<T>,")
        require(native, "owner: PhantomData<std::sync::Mutex<T>>,")
        # Compare by argument position, including the final mask parameter
        # which has a different local identifier in each macro.
        for table, emitter, constants, names, formals, weak_names in (
            ("ticket", "ticket_spec", orders, ("SNAPSHOT", "COMMIT", "REFRESH"),
             ("load", "win", "loss"), ("snapshot", "commit", "refresh_order")),
            ("box", "box_spec", native, ("EXCHANGE", "MASK_READ", "RESERVE", "RECLAIM"),
             ("swap", "load", "claim", "return_id"), ("exchange", "inspect", "reserve_order", "recycle_order")),
        ):
            require(native, f"{table}_orderings!(rust_{table}_orderings);")
            require(parameters, f"{table}_orderings!({emitter});")
            args = ",".join(f"${arg}:ident" for arg in formals)
            require(constants, f"macro_rules! rust_{table}_orderings {{ ({args})=>")
            require(parameters, f"macro_rules! {emitter} {{ ({args.replace('return_id', 'retire')})=>")
            for name, arg, spec in zip(names, formals, weak_names):
                require(constants, f"const {name}:Ordering=Ordering::${arg};")
                arg = arg.replace("return_id", "retire")
                require(parameters, f"spec fn {spec}()->Ordering {{Ordering::${arg}}}")
        require(orders, "$emit!(Acquire,AcqRel,Acquire);")
        require(orders, "$emit!(AcqRel,Relaxed,Acquire,Release);")
        require(orders, "$word.load(SNAPSHOT $(,$arg)*)")
        require(orders, "$mask.load(MASK_READ $(,$arg)*)")
        require(orders, "$word.compare_exchange($old,$new,COMMIT,REFRESH $(,$arg)*)")
        require(orders, "$mask.compare_exchange($old,$new,RESERVE,MASK_READ $(,$arg)*)")
        require(orders, "$mask.fetch_or($bits,RECLAIM $(,$arg)*)")
        require(swaps, "box_swap!(@exchange $slot,$ptr $(,$backend $grant)?)")
        require(swaps, "box_swap!(@exchange $slot,core::ptr::null_mut::<$t>() $(,$backend $grant)?)")
        require(swaps, "(@exchange $slot:expr,$ptr:expr)=>{$slot.swap($ptr,EXCHANGE)};")
        require(swaps, "(@exchange $slot:expr,$ptr:expr,sc $grant:expr)=>{$slot.swap($grant,$ptr)};")
        require(swaps, "(@exchange $slot:expr,$ptr:expr,weak $grant:expr)=>{$slot.replace($grant,$ptr)};")
        exact(cell, "new", "Self {value:AtomicPtr::new(ptr::null_mut()),owner:PhantomData,}")
        exact(cell, "drop", "drop(self.take());")
        exact(adapter, "place", "self.store(value);")
        exact(adapter, "remove", "self.take()")
        # The SC retry proof supplies a finite interference prefix and
        # returns its length alongside the same answer. Check that both
        # production loops still refresh the word before trying again.
        index = native.split("impl IndexQueue {", 1)[1].split("pub(super) trait Transfer", 1)[0]
        require(index, "pub const CAPACITY:usize=7;")
        require(api, "pub const CAPACITY:usize=7;")
        init = compact(exact(index, "new", "Self(AtomicU64::new(0))"))
        init = init.removeprefix("Self(").removesuffix(")").replace("AtomicU64::", "super::PAtomicU64::")
        exact(index, "reserve_mask", "reserve_mask(bits)")
        exact(index, "release_mask", "assert!(index<7);released(index)")
        exact(index, "try_push", "self.push(id,false)")
        exact(index, "try_push_local", "self.push(id,true)")
        exact(api, "new", "Self(Transport::new())")
        exact(api, "default", "Self::new()")
        exact(transport, "new", """
            Self {
                free:AtomicU8::new(127),
                fifo:IndexQueue::new(),
                cells:std::array::from_fn(|_|C::default()),
            }
        """)
        exact(native.split("impl<T> Default for Cell<T>", 1)[1], "default", "Self::new()")
        for query in ("len", "is_empty", "is_closed"):
            exact(api, query, f"self.0.fifo.{query}()")
        high = exact(index, "snapshot", "queue_atomic!(observe self.0).to_le_bytes()[7]")
        length = exact(index, "len", "(self.snapshot() & 7) as usize")
        empty = exact(index, "is_empty", "self.len()==0")
        closed = exact(index, "is_closed", "self.snapshot()>=8")
        movable = exact(index, "has_movable", "victim(queue_atomic!(observe self.0).to_le_bytes()).is_some()")
        apply = exact(index, "apply_word<R>", """
            let mut current = queue_atomic!(observe self.0);
            loop {
                let (next,result) = step(current);
                let attempt = index_attempt!(current,next,result,queue_atomic!(commit self.0,current,next));
                if let Some(answer) = refresh_word!(current,attempt) { return answer; }
            }
        """)
        reserve = exact(transport, "reserve", """
            let mut bits = queue_atomic!(available self.free);
            loop {
                let attempt = index_attempt!(reserve IndexQueue::reserve_mask(bits),index,remaining,
                    queue_atomic!(reserve self.free,bits,remaining),);
                if let Some(index) = refresh_word!(bits,attempt) { return index.map(usize::from); }
            }
        """)
        branch = compact(apply).split("iflet", 1)[1].removesuffix("}")
        mask = compact(reserve).split("iflet", 1)[1].removesuffix("}")
        mask = mask.replace("index.map(usize::from)", "answer").replace("index", "answer").replace("bits", "current")
        if branch != mask:
            raise ValueError("review mask and index retry exits")
        refresh = "iflet" + branch.replace("returnanswer;", "return(i,answer);")
        for function in ("claim_until_quiet", "publish_or_close_until_quiet", "reserve_until_quiet"):
            scope = retry.split(f"fn {function}(", 1)[1].split("fn ", 1)[0]
            require(scope, refresh)
        exact(index, "apply<R>", """
            self.apply_word(|word| {
                let (after,result)=step(word.to_le_bytes());
                (u64::from_le_bytes(after),result)
            })
        """)
        push = exact(index, "push", "if self.apply_word(|word|push_word(word,id,local)){Ok(())}else{Err(id)}")
        exact(index, "try_pop", "self.apply_word(pop_word)")
        exact(index, "try_steal", "self.apply_word(|word|steal_word(word,word.to_le_bytes(),false))")
        exact(index, "try_steal_oldest", "self.apply_word(|word|steal_word(word,word.to_le_bytes(),true))")
        seal = exact(index, "close", "self.apply(|b|(seal(b),b[7]<8))")
        seal = compact(seal).split("|b|", 1)[1][:-1].replace("seal(b)", "super::seal(b)")
        # A public claim must retire exactly the cell identified by its
        # selected policy. Rejection must return the original box.
        require(native, "transport_api!(BoxQueue,Box<T>);")
        exact(api, "try_push", "self.0.push(value,false)")
        exact(api, "try_push_local", "self.0.push(value,true)")
        for policy in ("try_pop", "try_steal", "try_steal_oldest"):
            exact(api, policy, f"self.0.fifo.{policy}().map(|i| self.0.release(i as usize))")
        exact(api, "close", "self.0.close()")
        exact(transport, "close", """
            close_transport!(self.fifo.close(),bit,queue_atomic!(release self.free,bit))
        """)
        exact(transport, "push", """
            push_transport!(value,self.reserve(),index,self.cells[index].place(value),
                            self.fifo.push(index as u8,local).is_ok(),(),self.release(index),)
        """)
        exact(transport, "release", """
            release_transport!(self.cells[index].remove().expect("ticket requires initialized value"),
                               queue_atomic!(release self.free,IndexQueue::release_mask(index as u8)))
        """)
        store = compact(exact(cell, "store", """
            let (_,vacant)=box_install!(box_swap!(put self.value,Box::into_raw(value)));
            assert!(vacant,"slot must be reserved exclusively");
        """))
        take = compact(exact(cell, "take", """
            let value=box_swap!(take self.value,T);
            box_extract!(value,unsafe{Box::from_raw(value)})
        """))

        # The slot is selected only after the grant. SC exchanges receive
        # an extra exclusive pointer permission for the selected cell.
        def project_take(expr, permit, backend):
            return expr.replace("self.value", "q.cells[id as usize]").replace(
                ");", f",{backend} verus_exec_expr!(Tracked(&mut {permit})));", 1)

        require(root, "PAtomicPtr::new(core::ptr::null_mut::<T>())")
        insert = root.split("fn insert<T>", 1)[1].split("fn extract<T>", 1)[0]
        extract = root.split("fn extract<T>", 1)[1].split("fn shutdown<T>", 1)[0]
        dispose = root.split("fn dispose_pool<T>", 1)[1].split("fn thief_reclaim<T>", 1)[0]
        installed = store.split(";", 1)[0].replace("(_,vacant)", "(previous,vacant)")
        installed = installed.replace("self.value", "q.cells[id as usize]") + ";assert(vacant);"
        require(insert, installed.replace("Box::into_raw(value)", "p,sc verus_exec_expr!(Tracked(&mut cell))"))
        require(weak, installed.replace("Box::into_raw(value)", "ptr,weak grant"))
        swap, recover = take.split(";", 1)
        weak_take = project_take(swap.replace("letvalue=", "letprevious=") + ";", "perm", "weak")
        require(weak, weak_take + "let tracked d=detach_slot(s,id,token,take);")
        require(weak, "put.order==exchange()")
        require(weak, "take.order==exchange()")
        # Preserve the native ordering and the pointer argument in both
        # parts of the weak projection. Provenance stays in the PCell.
        # Check the selected reservation and reclamation sites against
        # the native macro arguments, including masked return order.
        require(fifo_ops, """
            macro_rules! fifo_orders {
                ($load:ident,$win:ident,$loss:ident) => {
                    verus! {
                        const SNAPSHOT:Ordering=Ordering::$load;
                        const COMMIT:Ordering=Ordering::$win;
                        const REFRESH:Ordering=Ordering::$loss;
                    }
                }
            }
            ticket_orderings!(fifo_orders);
        """)
        require(fifo_ops, """
            queue_atomic!(commit a,current,next,verus_exec_expr!(Tracked(&mut *vs)),
                verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *p)))
        """)
        require(address, """
            queue_atomic!(observe a,verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&*p)))
        """)
        require(address, """
            let (next,accepted)=push_word(word,id,local);
            let answer:Result<bool,u64>=index_attempt!(word,next,accepted,verus_exec_expr!(
                attempt(a,word,next,Tracked(&mut *p),Tracked(&mut *vs),Ghost(head),Ghost(last),Ghost(actual))));
        """)
        require(mask_ops, """
            macro_rules! mask_orders {
                ($swap:ident,$load:ident,$claim:ident,$retire:ident) => {
                    verus! {
                        const MASK_READ:Ordering=Ordering::$load;
                        const RESERVE:Ordering=Ordering::$claim;
                        const RECLAIM:Ordering=Ordering::$retire;
                    }
                }
            }
            box_orderings!(mask_orders);
        """)
        require(mask_ops, """
            queue_atomic!(release a,bits,verus_exec_expr!(Tracked(&mut *vs)),
                verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *p)))
        """)
        require(transfer, "let first = $close; let $bit = 128u8; let _ = $seal; first")
        require(address, "ticket_steps!(sealed_steps);")
        require(address, "let next=seal_packed(word);")
        require(address, "let after=seal_bytes(b);")
        require(address, "u64_from_le_bytes(&after)")
        require(address, "let result=attempt(fifo,word,next,Tracked(&mut *point),Tracked(&mut *view),Ghost(base),Ghost(last),Ghost(actual));")
        require(address, "close_transport!(true,flag,verus_exec_expr!({ let (_,Ghost(event))=set_bits(mask,flag,Tracked(&mut *bits), Tracked(&mut *owner),Ghost(base),Ghost(last),Ghost(before));")
        require(address, "let (observed,_,Ghost(read))=queue_atomic!(available mask, verus_exec_expr!(Tracked(&mut *owner)),verus_exec_expr!(Tracked(&*bits)));")
        require(address, "let choice=reserve_mask(observed);")
        require(address, "let (candidate,allowed)=push_word(observed,id,local);")
        require(address, "let attempt_result=attempt(a,observed,candidate,Tracked(&mut *p),Tracked(&mut *view),Ghost(base),Ghost(base),Ghost(0u64));")
        require(address, "let (candidate,result)=pop_word(word);")
        require(address, """index_attempt!(word,candidate,result,verus_exec_expr!({
        let cas=attempt(fifo,word,candidate,Tracked(&mut *point),Tracked(&mut *reader),
            Ghost(base),Ghost(last),Ghost(one_word(id,local)|(8u64<<56)));
        proof {
            if cas.is_ok() {
                let c=cas.unwrap()@;
                ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
                ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
            }
        }
        cas
    }))""")
        require(address, "let (p,owned,Ghost(taken))=retire_at(cells,index,Tracked(&mut *states),Tracked(&mut *view),mask,Tracked(&mut *bits),Ghost(base),Ghost(last+1),Ghost(before|128u8));")
        require(address, "Ok(box_extract!(p,consume(p,owned)).unwrap())")
        require(address, "let result=deliver_cell(RetryPoint::Publish,&cells,id,local,Tracked(&mut states),")
        require(address, "let result=deliver_cell(stage,&cells,id,local,Tracked(&mut states),")
        require(address, "if let Some(response)=refresh_word!(current,answer) { return Ok(response); }")
        require(address, "let (updated,accepted)=push_word(current,id,local);")
        require(address, "index_attempt!(current,updated,accepted,verus_exec_expr!(attempt(fifo,current,updated,Tracked(&mut *point),Tracked(&mut *sender),Ghost(head),Ghost(head+1),Ghost(8u64<<56))))")
        require(address, "let (next,granted)=push_word(seen,id,local);")
        require(address, "index_attempt!(seen,next,granted,verus_exec_expr!(attempt(fifo,seen,next,Tracked(&mut *point),Tracked(&mut *sender),Ghost(head),Ghost(head+1),Ghost(8u64<<56))))")
        require(address, "let result=close_word(&fifo,Tracked(&mut point),Tracked(&mut view),head,head,Ghost(0u64));")
        require(address, "seal_returned(&mask,Tracked(&mut bits),Tracked(&mut view),base,Ghost(base@+1),Ghost(choose_slot(127).1));")
        require(address, "let result=closed_publish_retry(&fifo,id,local,Tracked(&mut point),Tracked(&mut sender),head);")
        require(address, "let (p,receipt,Ghost(removal))=retire_at(&cells,id,Tracked(&mut states),Tracked(&mut sender),&mask,Tracked(&mut bits),base,Ghost(base@+2),Ghost(left|128u8));")
        require(address, "Ok(box_extract!(p,consume(p,receipt)).unwrap())")
        require(transfer, "let value = $take; let _ = $release; value")
        require(transfer, """
            match $ticket {
                None => Err($value),
                Some($index) => {
                    $place;
                    if $publish {Ok($accepted)} else {Err($recover)}
                }
            }
        """)
        require(address, """
            queue_atomic!(reserve mask,current,left,verus_exec_expr!(Tracked(&mut *view)),
                verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *bits)))
        """)
        require(address, """
            let bit=released(id);
            let (_,Ghost(give))=set_bits(mask,bit,Tracked(&mut *bits),
                Tracked(&mut *view),Ghost(base),Ghost(last),Ghost(before));
        """)
        require(address, "box_orderings!(address_order);")
        require(address, """
            macro_rules! address_order {
                ($swap:ident,$read:ident,$reserve:ident,$give:ident) => {
                    verus! {const EXCHANGE:Ordering=Ordering::$swap;}
                };
            }
        """)
        exact(address, "exchange_address", """
            let ghost before=*pt;
            let ghost start=view@;
            let tracked rel=ReleaseViewSeen::new();
            let (previous,Tracked(acq),Ghost(op))=a.swap(next,EXCHANGE,
                Tracked(&mut *view),Tracked(rel),Tracked(&mut *pt));
            let ghost c=Rmw{before,after:*pt,start,end:view@,previous,next,
                release:rel@,acquire:acq@,op,order:EXCHANGE};
            (previous,Ghost(c))
        """)
        require(address, """
            let tracked mut state=states.tracked_remove(id);
            let cell=&cells[id as usize];
            let result=move_address(&cell.0,&cell.1,next,Tracked(incoming),
                Tracked(&mut state),Tracked(&mut *view));
            proof {states.tracked_insert(id,state);
        """)
        put_cell = installed.replace("q.cells[id as usize]", "slot").replace(
            "Box::into_raw(value)", "next,weak grant").replace("(previous,vacant)", "(p,vacant)")
        take_cell = swap.split("=", 1)[1].replace("self.value,T", "slot,T,weak grant")
        exact(address, "move_address<T>", """
            let (prior,Ghost(event))=exchange_address(address,next.addr(),
                Tracked(&mut s.word),Tracked(&mut *view));
            proof {extend(event,s.base,s.last,(*s.ptr.value()).addr());}
            let grant=Tracked(&mut s.ptr);
            let previous=if next.addr()==0 {
                assert(incoming.is_none());
                TAKE
            } else {
                assert(old(s).receipt.is_none());
                PUT
                p
            };
            assert(previous.addr()==prior);
            let tracked mut returned=incoming;
            proof {
                vstd::modes::tracked_swap(&mut returned,&mut s.receipt);
                s.last=s.last+1;
            }
            assert(s.receipt==incoming);
            (previous,Tracked(returned),Ghost(event))
        """.replace("PUT", put_cell).replace("TAKE", take_cell))
        for scope, name, grant in ((insert, "reclaimed", "cell"), (extract, "p", "cell"),
                                   (dispose, "claimed", "perm")):
            actual = project_take(swap.replace("letvalue=", f"let{name}=") + ";", grant, "sc")
            require(scope, actual)
            if name == "claimed":
                receipt = "verus_exec_expr!({let tracked raw=pending.tracked_remove(id);consume(claimed,Tracked(raw))})"
            else:
                require(scope, "release_transport!(")
                receipt = "verus_exec_expr!(Tracked(payload))"
            recovery = recover.replace("unsafe{Box::from_raw(value)}", receipt).replace("(value,", f"({name},")
            require(scope, recovery)
            if name != "claimed":
                ordered(compact(scope).split("release_transport!(", 1)[1], actual, recovery,
                        "release_slot(&q.mask,Tracked(&mut r.bits),id,")

        # Each call observes a single word. Reuse its byte round trip.
        load = "queue_atomic!(observe self.0).to_le_bytes()"
        reply = "if answer {" + push.split("{", 1)[1]
        attempt = compact(apply).split("letattempt=", 1)[1].split(";", 1)[0]
        attempt = attempt.replace("queue_atomic!(commitself.0,current,next)",
                                  "cell.compare_exchange(permission,current,next)")
        if "queue_atomic!" in attempt:
            raise ValueError("review native index CAS projection")
        return (OBSERVE.replace("REPLY", reply).replace("NATIVE_ATTEMPT", attempt)
                .replace("NATIVE_SEAL", seal).replace("NATIVE_INIT", init)
                .replace("HIGH", high.replace(load, "bytes"))
                .replace("LENGTH", length.replace("self.snapshot()", "high"))
                .replace("EMPTY", empty.replace("self.len()", "length"))
                .replace("CLOSED", closed.replace("self.snapshot()", "high"))
                .replace("MOVABLE", movable.replace(load, "bytes").replace("victim(", "super::victim(")))

    witness = project(*sources)
    mutations = (
        (0, "to_le_bytes()[7]", "to_le_bytes()[6]"),
        (0, "self.snapshot() & 7", "self.snapshot() & 3"),
        (0, "self.len() == 0", "self.len() == 1"),
        (0, "self.snapshot() >= 8", "self.snapshot() > 8"),
        (0, "to_le_bytes()).is_some()", "to_le_bytes()).is_none()"),
        (0, "reserve_mask(bits)\n", "reserve_mask(127)\n"),
        (0, "released(index)", "released(0)"),
        (0, "self.push(id, true)", "self.push(id, false)"),
        (0, "self.push(id, false)", "self.push(id, true)"),
        (0, "AtomicU64::new(0)", "AtomicU64::new(1)"),
        (0, "AtomicU8::new(127)", "AtomicU8::new(126)"),
        (7, "self.0.fifo.len()", "0"),
        (7, "self.0.fifo.is_empty()", "false"),
        (7, "self.0.fifo.is_closed()", "false"),
        (0, "Box::from_raw(value)", "Box::from_raw(ptr::null_mut())"),
        (0, "Box::into_raw(value)", "ptr::null_mut()"),
        (0, "drop(self.take());", ""),
        (0, "self.cells[index].place(value)", "self.cells[0].place(value)"),
        (1, "$slot.swap($ptr, EXCHANGE)", "$slot.load(EXCHANGE)"),
        (2, "AcqRel, Relaxed", "Relaxed, Relaxed"),
        (3, "take q.cells[id as usize]", "take q.cells[0]"),
        (4, "take.order==exchange()", "true"),
        (4, "weak grant", "weak stale"),
        (0, "refresh_word!(bits, attempt)", "refresh_word!(other, attempt)"),
        (0, "commit self.0, current, next", "commit self.0, next, current"),
        (5, "return (i,answer);", "return (i,None);"),
        (0, "Ordering::$claim", "Ordering::$load"),
        (2, "COMMIT, REFRESH", "COMMIT, SNAPSHOT"),
        (6, "Ordering::$retire", "Ordering::$claim"),
        (7, "self.0.push(value, true)", "self.0.push(value, false)"),
        (7, "self.0.release(i as usize)", "self.0.release(0)"),
        (7, ".try_steal_oldest()", ".try_steal()"),
        (8, "Ordering::$swap", "Ordering::$give"),
        (8, "a.swap(next,EXCHANGE,", "a.swap(0,EXCHANGE,"),
        (8, "exchange_address(address,next.addr()", "exchange_address(address,0"),
        (8, "put slot,next,weak grant", "put slot,previous,weak grant"),
        (8, "take slot,T,weak grant", "take slot,T,weak stale"),
        (8, "let cell=&cells[id as usize]", "let cell=&cells[0]"),
        (8, "states.tracked_remove(id)", "states.tracked_remove(0)"),
        (8, "states.tracked_insert(id,state)", "states.tracked_insert(0,state)"),
        (8, "reserve mask,current,left", "reserve mask,left,current"),
        (8, "let bit=released(id)", "let bit=released(0)"),
        (9, "Ordering::$retire", "Ordering::$claim"),
        (9, "release a,bits", "release a,0"),
        (10, "let _ = $release;", ""),
        (10, "Err($recover)", "Ok($accepted)"),
        (8, "observe a,", "observe other,"),
        (8, "push_word(word,id,local)", "push_word(word,0,local)"),
        (8, "attempt(a,word,next,", "attempt(a,next,word,"),
        (11, "Ordering::$loss", "Ordering::$load"),
        (11, "commit a,current,next", "commit a,next,current"),
        (10, "let $bit = 128u8;", "let $bit = 0u8;"),
        (10, "let _ = $seal;", "let _ = ();"),
        (8, "ticket_steps!(sealed_steps);", ""),
        (8, "seal_packed(word)", "word"),
        (8, "seal_bytes(b)", "b"),
        (8, "u64_from_le_bytes(&after)", "u64_from_le_bytes(&b)"),
        (8, "attempt(fifo,word,next,", "attempt(fifo,next,word,"),
        (8, "set_bits(mask,flag,", "set_bits(mask,0u8,"),
        (8, "available mask,", "available other,"),
        (8, "reserve_mask(observed)", "reserve_mask(0)"),
        (8, "push_word(observed,id,local)", "push_word(observed,id,false)"),
        (8, "attempt(a,observed,candidate,", "attempt(a,candidate,observed,"),
        (8, "pop_word(word);", "pop_word(0);"),
        (8, "index_attempt!(word,candidate,result,", "index_attempt!(word,word,result,"),
        (8, "retire_at(cells,index,", "retire_at(cells,0,"),
        (8, "consume(p,owned)", "consume(p,other)"),
        (8, "deliver_cell(RetryPoint::Publish,", "deliver_cell(RetryPoint::Close,"),
        (8, "deliver_cell(stage,&cells,id,local", "deliver_cell(stage,&cells,id,false"),
        (8, "refresh_word!(current,answer)", "refresh_word!(seen,answer)"),
        (8, "push_word(current,id,local)", "push_word(current,id,false)"),
        (8, "index_attempt!(current,updated,accepted,", "index_attempt!(current,updated,granted,"),
        (8, "push_word(seen,id,local)", "push_word(seen,id,false)"),
        (8, "attempt(fifo,seen,next,", "attempt(fifo,next,seen,"),
        (8, "let result=close_word(&fifo,", "let result=close_word(&other,"),
        (8, "seal_returned(&mask,Tracked(&mut bits),Tracked(&mut view),", "seal_returned(&mask,Tracked(&mut bits),Tracked(&mut sender),"),
        (8, "closed_publish_retry(&fifo,id,local,", "closed_publish_retry(&fifo,id,false,"),
        (8, "let (p,receipt,Ghost(removal))=retire_at(&cells,id,", "let (p,receipt,Ghost(removal))=retire_at(&cells,0,"),
        (8, "Ok(box_extract!(p,consume(p,receipt))", "Ok(box_extract!(p,consume(p,other))"),
    )
    for index, before, after in mutations:
        changed = sources.copy()
        changed[index] = changed[index].replace(before, after, 1)
        try:
            project(*changed)
        except ValueError:
            continue
        raise ValueError(f"BoxQueue mutation survived: {before}")
    return f"BoxQueue source sites matched. {len(mutations)} mutations rejected.", witness


HISTORY = r"""// Each environment swap summarizes changes before one CAS. Once
// the prefix ends, the last observation is stable.
#[verifier::spinoff_prover]
fn HISTORY_NAME(cell:&super::PAtomicU64,Tracked(p):Tracked<&mut super::PermissionU64>,
    words:&Vec<[u8;8]>,INPUTS)->(out:(usize,ANSWER))
    requires words.len()>0,old(p).id()==cell.id(),old(p).value()==super::encoded(words@[0]),
        forall|i:int| 0<=i<words.len() ==> super::valid(#[trigger] words@[i]),
        STABILITY
    ensures out.0<words.len(),final(p).id()==cell.id(),
        forall|k:int| 0<=k<out.0 ==> #[trigger] words@[k]!=words@[k+1],
        ({
            let i=out.0 as int;
            let j=if i+1<words.len() {i+1} else {i};
            let seen=words@[i];
RELATION
        }),
{
    let mut current=cell.load(Tracked(&*p));
    let mut i=0usize;
    loop
        invariant i<words.len(),p.id()==cell.id(),p.value()==current,
            current==super::encoded(words@[i as int]),
            forall|j:int| 0<=j<words.len() ==> super::valid(#[trigger] words@[j]),
            STABILITY
            forall|k:int| 0<=k<i ==> #[trigger] words@[k]!=words@[k+1],
        decreases words.len()-i,
    {
        let seen=super::snapshot(current);
        proof {super::injective(seen,words@[i as int]);}
        let j=if i+1<words.len() {i+1} else {i};
        let now=words[j];
        if i<j {
            let _=cell.swap(Tracked(&mut *p),vstd::bytes::u64_from_le_bytes(&now));
        }
        let (fresh,result)=OPERATION(cell,Tracked(&mut *p),seen,ARGSGhost(now));
        if let Some(reply)=result {return (i,reply);}
        current=fresh;
        assert(current==super::encoded(now));
        assert(words@[i as int]!=words@[j as int]);
        i+=1;
    }
}

"""


def history(name, inputs, answer, operation, args, relation, stability=""):
    return (HISTORY.replace("HISTORY_NAME", name).replace("INPUTS", inputs)
            .replace("ANSWER", answer).replace("OPERATION", operation)
            .replace("ARGS", args).replace("RELATION", relation).replace("STABILITY", stability))


PUBLISH = history("public_until_quiet", "id:u8,local:bool", "Result<(),u8>",
                  "public_publish", "id,local,", r"""
            match out.1 {
                Err(back)=>id==back && final(p).value()==super::encoded(words@[j])
                    && (super::closed(seen) || super::len(seen)>=7 || id>=128),
                Ok(())=>seen==words@[j] && !super::closed(seen) && id<128 && super::len(seen)<7
                    && final(p).value()==super::stamp(super::encoded(seen),if local {(id+128) as u8} else {id}),
            }""")

CLAIM = history("claim_until_quiet", "steal:bool,oldest:bool", "Option<u8>",
                "public_claim", "steal,oldest,", r"""
            match out.1 {
                None=>final(p).value()==super::encoded(words@[j])
                    && (if oldest || steal {super::blocked(seen)} else {super::len(seen)==0}),
                Some(id)=>seen==words@[j] &&
                    exists|b:[u8;8]| #[trigger] super::encoded(b)==final(p).value()
                        && removal(seen,b,id,steal,oldest),
            }""")


CLOSE = history("close_until_quiet", "", "bool", "public_close", "", r"""
            if out.1 {
                seen==words@[j] && sealed_result(seen,final(p).value())
            } else {
                super::closed(seen) && super::closed(words@[j])
                    && final(p).value()==super::encoded(words@[j])
            }""", "preserves_seal(words@),")


OBSERVE = (HERE / "proofs/support/public_queue.rs").read_text().replace(
    "NATIVE_HISTORIES", PUBLISH + CLAIM + CLOSE)


def projection(owner, witness):
    # Keep owner macros in their own module before importing the queue.
    # This is the same lexical separation used in index_progress.rs.
    client = (HERE / "proofs/support/owner_queue.rs").read_text()
    # Reuse the physical SC take already matched to Cell::take. The
    # counted client consumes each inner credit directly in array order.
    root = (HERE / "proofs/index_history.rs").read_text()
    start = root.index("let claimed=box_swap!", root.index("fn dispose_pool<T>"))
    end = root.index("values.push(item);", start)
    take = (root[start:end].strip().replace(",T,sc ", ",Counted<T>,sc ")
            .replace("null_mut::<T>()", "null_mut::<Counted<T>>()")
            .replace("consume(claimed,", "super::consume(claimed,")
            .replace("occupied_value(&r,", "super::occupied_value(&r,"))
    if client.count("PROJECTED_TAKE") != 2 or take.count("Counted<T>") != 2:
        raise ValueError("review counted array extraction")
    client = f'include!("{HERE}/src/box_extract.rs");\n' + client.replace("PROJECTED_TAKE", take)
    # Reuse the native count and anchor projections. Only the queue
    # client inserts a rollback before the owner probe.
    for original, changed in (
        ("fn checked_cycle<T>(value:T,trace:", "fn queued_cycle<T>(value:T,pinned:bool,trace:"),
        ("let seen=trace[i].2;", """let seen=trace[i].2;
        let pinned=trace[i].0;
        let staged=park_owner((current.owner.unwrap(),current.anchor),pinned);"""),
        ("p,owner,seen,Tracked(owners));", """p,owner,seen,Tracked(owners));
        assert(rest.count.value()==2);"""),
        ("let held=incoming.borrow_active();", """let held=incoming.borrow_active();
        let recovered=unpark_owner(staged);
        let returned=if trace[i].1%2==1 {
            rollback_pair(recovered.0,recovered.1,pinned)
        } else { recovered };
        current=ActiveCopy{owner:Some(returned.0),anchor:returned.1};
        assert(owners.count.value()==3 && expanded.count.value()==3);"""),
        ("let anchor=direct.anchor;", """let anchor=direct.anchor;
    let staged=park_owner((owner,anchor),pinned);"""),
        ("assert(granted);", """assert(granted);
    let (owner,anchor)=unpark_owner(staged);"""),
        ("let pending=owner.release_if_shared(p,2,", """let (owner,anchor)=rollback_pair(owner,anchor,pinned);
    let pending=owner.release_if_shared(p,2,"""),
    ):
        if owner.count(original) != 1:
            raise ValueError(f"review queue weak projection: {original}")
        owner = owner.replace(original, changed)
    return ("mod counted {\n" + owner + witness + client + f'}}\ninclude!("{HERE}/proofs/index_overlap.rs");\n')


def verify(directory, verifier, owner, witness):
    source = projection(owner, witness)
    target = Path(directory) / "queue_projection.rs"
    command = [verifier, str(target), "--verify-only-module", "counted"]
    target.write_text(source)
    subprocess.run(command, cwd=HERE.parents[1], check=True)
    cases = [
        ("dispose_without_anchor", "let Tracked(mut current)=root.release(Tracked(initial),|_abandoned:T| ()).unwrap_err();",
         "let tracked mut current=initial;", "assert(current.count.value()==credits(&r,7))", 1),
        ("dispose_in_order", "let Tracked(left)=handle.release(Tracked(current),|_:T| ()).unwrap_err();",
         "let tracked left=current;", "assert(left.count.value()+1==before)", 1),
        ("drain_public", "delivered.push(ticket);", "delivered.push(0u8);",
         "assert(delivered@ =~= earlier+seq![ticket])", 1),
        ("public_commits", "if take {delivered=delivered+1;}", "if take {delivered=delivered+2;}",
         "assert(super::len(after)+delivered==super::len(initial)+accepted)", 1),
        ("public_commits", "if first {closes=closes+1;}", "if first {closes=closes+2;}",
         "assert(closes<=1)", 1),
        ("public_close", "if let Some(first)=refresh_word!(current,elect) {",
         "if let Some(first)=refresh_word!(current,elect) {let first=!first;",
         "assert(first==!super::closed(b))", 1),
        ("public_claim", "let selected=index_attempt!(current,next,result,cell.compare_exchange(permission,current,next));",
         """let selected=index_attempt!(current,next,result,cell.compare_exchange(permission,current,next));
            let selected=match selected {Err(_)=>Ok(result),other=>other};""",
         "assert(super::encoded(after)==perm.value())", 1),
        ("public_until_quiet", "current=fresh;", "current=0u64;", "assert(current==super::encoded(now))", 3),
        ("public_publish", "Err(id)", "Err(0u8)", "assert(back==id)", 1),
        ("public_publish", "let attempt=index_attempt!(current,next,result,cell.compare_exchange(permission,current,next));",
         "let attempt=index_attempt!(current,next,result,cell.compare_exchange(permission,current,next)); let attempt=match attempt {Err(_)=>Err(current),other=>other};",
         "assert(current==perm.value())", 1),
        ("observe_index", "let length=(high & 7) as usize;", "let length=(high & 3) as usize;",
         "assert(length==super::len(bytes))", 1),
        ("live_handoffs", """let (removed,Tracked(rest))=drop_active(slot.borrow_mut(Tracked(&mut *permit)),
            p,owner,seen,Tracked(owners));""",
         "let tracked rest=owners; let removed:Option<Counted<T>>=None;", "assert(rest.count.value()==2)", 1),
        ("queued_owner", "let Tracked(rest)=first.release(Tracked(pool),|_:T| ()).unwrap_err()",
         "let Tracked(rest):Tracked<Pool<T>>=Tracked(pool)", "assert(rest.count.value()==1)", 1),
        ("queued_cycle", "let Tracked(roots)=anchor.release(Tracked(roots),|_:Slot<T>| ()).unwrap_err();",
         "", "assert(roots.count.value()==2 && owners.count.value()==2)", 2),
        ("dispose_owners", "vec_index_mut(&mut batch,index)", "vec_index_mut(&mut batch,6-index)",
         "assert(slot==super::occupied_value(&r,id))", 1),
        ("dispose_owners", "let Tracked(rest)=owner.release(Tracked(current),|_:T| ()).unwrap_err();",
         "let tracked rest=current;", "assert(rest.count.value()+1==before)", 1),
        ("offer_owner", "let Tracked(reduced)=back.release(Tracked(current),|_:T| ()).unwrap_err();",
         "let tracked reduced=current;", "assert(reduced.count.value()==s.count.value())", 1),
        ("claim_owner", "let Tracked(rest)=owner.release(Tracked(current),|_item:T| ()).unwrap_err();",
         "let tracked rest=current;", "assert(rest.count.value()+1==s.count.value())", 1),
        ("closing_batch", "let Tracked(rest)=back.release(Tracked(live),|_lost:T| ()).unwrap_err();",
         "let tracked rest=live;", "assert(rest.count.value()==s.count.value())", 1),
        ("burst", "Tracked(current),false,false);", "Tracked(current),true,false);", "assert(won)", 1),
    ]
    for function, original, replacement, marker, copies in cases:
        if source.count(original) != copies:
            raise ValueError(f"review {function} queue transition")
        target.write_text(source.replace(original, replacement, 1))
        mutant = subprocess.run([*command, "--verify-function", function], cwd=HERE.parents[1],
                                text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if (not mutant.returncode or "assertion failed" not in mutant.stdout or
                marker not in mutant.stdout):
            raise RuntimeError(f"unexpected {function} queue mutation: {mutant.stdout}")
    print(f"Queued owner projection matched. {len(cases)} debit and service mutations rejected.")
