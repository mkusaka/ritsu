// Project the outer Mutex as an exclusively borrowed cell. Free-list
// metadata remains an argument of the existing arena refinement.
verus! {
type Table<T>=PCell<Arena<T>>;
type HeldTable<T>=(Counted<Table<T>>,Tracked<Pool<Table<T>>>,
    Tracked<vstd::cell::pcell::PointsTo<Arena<T>>>);
type StoredClaim<T>=(Lease<T>,HeldTable<T>);

spec fn holds_table<T>(h:&HeldTable<T>)->bool {
    &&& linked(h.0.ptr.as_ptr(),&h.1@) && owns(&h.1@,&h.0.ownership@)
    &&& h.1@.count.value()==1
    &&& h.2@.id()==h.1@.credit.resource().value().value.id()
}

fn hold_table<T>(slots:Arena<T>)->(out:HeldTable<T>)
    requires size_of::<Allocation<Table<T>>>()>0,
    ensures holds_table(&out),*out.2@.value()==slots,
{
    let (table,permit)=PCell::new(slots);
    let (p,Tracked(mut roots),credit)=first(table);
    let root=Counted{ptr:owner_pointer!(new p),ownership:credit};
    let owner=root.clone_once(Tracked(&mut roots)).unwrap();
    // The external slab handle can disappear before the group drains.
    let rest=root.release(Tracked(roots),|_:Table<T>| ()).unwrap_err();
    assert(rest@.count.value()==1);
    (owner,rest,permit)
}
}
