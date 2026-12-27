"""Check that SC queue cells use the native exchange and transfer sites.

This is a source guard, not a Rust parser or verifier. It maps Box ownership
to RawBox and checks the expressions against the separately verified
index_history root. No extra copy of the proof runs.
"""
from pathlib import Path

HERE = Path(__file__).resolve().parent


def check(compact, exact, ordered):
    files = ("src/box_queue.rs", "src/box_extract.rs", "src/queue_orders.rs", "proofs/index_history.rs")
    sources = [(HERE / path).read_text() for path in files]

    def require(text, fragment):
        if compact(text).count(compact(fragment)) != 1:
            raise ValueError(f"review BoxQueue projection: {fragment}")

    def project(native, swaps, orders, root):
        cell = native.split("impl<T> Cell<T>", 1)[1].split("pub struct IndexQueue", 1)[0]
        adapter = native.split("impl<T> Transfer for Cell<T>", 1)[1]
        transport = native.split("impl<C: Transfer> Transport<C>", 1)[1]
        if "unsafeimpl" in compact(native):
            raise ValueError("review BoxQueue auto traits")
        require(native, "value:AtomicPtr<T>,")
        require(native, "owner: PhantomData<std::sync::Mutex<T>>,")
        require(native, "const EXCHANGE:Ordering=Ordering::$swap;")
        require(orders, "$emit!(AcqRel,Relaxed,Acquire,Release);")
        require(swaps, "box_swap!(@exchange $slot,$ptr $(,$backend $grant)?)")
        require(swaps, "box_swap!(@exchange $slot,core::ptr::null_mut::<$t>() $(,$backend $grant)?)")
        require(swaps, "(@exchange $slot:expr,$ptr:expr)=>{$slot.swap($ptr,EXCHANGE)};")
        require(swaps, "(@exchange $slot:expr,$ptr:expr,sc $grant:expr)=>{$slot.swap($grant,$ptr)};")
        exact(cell, "new", "Self {value:AtomicPtr::new(ptr::null_mut()),owner:PhantomData,}")
        exact(cell, "drop", "drop(self.take());")
        exact(adapter, "place", "self.store(value);")
        exact(adapter, "remove", "self.take()")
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
        def sc(expr, permit):
            return expr.replace("self.value", "q.cells[id as usize]").replace(
                ");", f",sc verus_exec_expr!(Tracked(&mut {permit})));", 1)

        require(root, "PAtomicPtr::new(core::ptr::null_mut::<T>())")
        insert = root.split("fn insert<T>", 1)[1].split("fn extract<T>", 1)[0]
        extract = root.split("fn extract<T>", 1)[1].split("fn shutdown<T>", 1)[0]
        dispose = root.split("fn dispose_pool<T>", 1)[1].split("fn thief_reclaim<T>", 1)[0]
        installed = store.split(";", 1)[0].replace("(_,vacant)", "(previous,vacant)")
        installed = installed.replace("Box::into_raw(value)", "p,sc verus_exec_expr!(Tracked(&mut cell))")
        require(insert, installed.replace("self.value", "q.cells[id as usize]") + ";assert(vacant);")
        swap, recover = take.split(";", 1)
        for scope, name, grant in ((insert, "reclaimed", "cell"), (extract, "p", "cell"),
                                   (dispose, "claimed", "perm")):
            actual = sc(swap.replace("letvalue=", f"let{name}=") + ";", grant)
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

    project(*sources)
    for index, before, after in (
        (0, "Box::from_raw(value)", "Box::from_raw(ptr::null_mut())"),
        (0, "Box::into_raw(value)", "ptr::null_mut()"),
        (0, "drop(self.take());", ""),
        (0, "self.cells[index].place(value)", "self.cells[0].place(value)"),
        (1, "$slot.swap($ptr, EXCHANGE)", "$slot.load(EXCHANGE)"),
        (2, "AcqRel, Relaxed", "Relaxed, Relaxed"),
        (3, "take q.cells[id as usize]", "take q.cells[0]"),
    ):
        changed = sources.copy()
        changed[index] = changed[index].replace(before, after, 1)
        try:
            project(*changed)
        except ValueError:
            continue
        raise ValueError(f"BoxQueue mutation survived: {before}")
    print("BoxQueue source sites matched. Seven mutations rejected.")
