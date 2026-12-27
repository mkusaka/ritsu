// The same AcqRel exchange marks a wake or seals a retired child.
// Only the owner about to poll a live child writes false.
macro_rules! gate_steps {
    ($wrap:ident) => {
        $wrap! {
            fn exchange_gate(cell:&AtomicBool, publish:bool)->bool {
                cell.swap(publish,Ordering::AcqRel)
            }
        }
    };
}
