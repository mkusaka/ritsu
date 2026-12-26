// Requires the irc11 branch of Verus and vstd built with weak-memory.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;

verus! {

spec fn acquire() -> bool { !cfg!(relaxed_control) }

// One writer stores data, then releases a flag. The reader observes that
// specific flag write, then reads data. No later data writes intervene.
proof fn message_passing(
    initial_data: AtomicPointsTo<u64>, data: AtomicPointsTo<u64>,
    initial_flag: AtomicPointsTo<bool>, flag: AtomicPointsTo<bool>,
    writer: ThreadView, after_data: ThreadView, after_flag: ThreadView,
    release_view: ThreadView, data_message: ThreadView, flag_message: ThreadView,
    reader: ThreadView, observed: ThreadView, after_read: ThreadView,
    acquire_view: ThreadView, read_message: ThreadView,
    data_ts: nat, flag_ts: nat, read_ts: nat, value: u64,
)
    requires
        store_relaxed(initial_data, data, writer, after_data, release_view,
            42, data_ts, data_message),
        data.hist().is_max_timestamp(data_ts),
        store_release(initial_flag, flag, after_data, after_flag,
            true, flag_ts, flag_message),
        if acquire() {
            load_acquire(flag, reader, observed, true, flag_ts, flag_message)
        } else {
            load_relaxed(flag, reader, observed, acquire_view, true, flag_ts, flag_message)
        },
        load_relaxed(data, observed, after_read, acquire_view, value, read_ts, read_message),
    ensures
        value == 42,
{
    ThreadView::contains_strict_contains(after_flag, after_data);
    if acquire() {
        ThreadView::contains_trans(observed, after_flag, after_data);
        data.get_timestamp_monotonic(observed, after_data);
    }
    assert(data.hist().contains_timestamp(read_ts));
    assert(read_ts <= data_ts);
    assert(data.hist().get(data_ts) == Some((42u64, data_message)));
}

} // verus!

fn main() {}
