//! A wake authorizes a retry, never an uncharged command.
use super::ledger::{self, Amount, Counter, Full};
#[cfg(verus_only)]
use ledger::{charges, net, refunds};
#[cfg(verus_only)]
use vstd::prelude::*;

/// End the charge before unlocking, not when the recipient drops the bytes.
#[cfg_attr(verus_only, verus_spec(r => ensures r == (taken.0, taken.2)))]
pub(super) fn release_page<T>(taken: (Vec<u8>, T, usize)) -> (Vec<u8>, usize) {
    let (page, _charge, start) = taken;
    (page, start)
}

#[cfg_attr(verus_only, verus_spec(
    requires bytes == net(*old(server)),
    ensures net(*final(server)) == 0, refunds(*final(server)) == refunds(*old(server)).push(bytes),
        charges(*final(server)) == charges(*old(server)),
))]
pub(super) fn release_base<C: Counter>(server: &mut C, bytes: usize) {
    server.release(bytes);
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    match attempt { Ok(a) => r == Ok::<Option<Amount>, ()>(Some(a)), _ => true },
    attempt == Err::<Amount, Full>(Full::Output) ==> r == Ok::<Option<Amount>, ()>(None),
    attempt == Err::<Amount, Full>(Full::Memory) ==> r.is_err(),
))]
pub(super) fn grant(attempt: Result<Amount, Full>) -> Result<Option<Amount>, ()> {
    match attempt {
        Ok(amount) => Ok(Some(amount)),
        Err(Full::Output) => Ok(None),
        Err(Full::Memory) => Err(()),
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires old(amount).n <= net(*old(server)), old(amount).n <= net(*old(used)),
        old(amount).output ==> old(amount).n <= net(*old(queued)),
    ensures final(amount).n == 0, final(amount).output == old(amount).output,
        charges(*final(server)) == charges(*old(server)), charges(*final(used)) == charges(*old(used)),
        charges(*final(queued)) == charges(*old(queued)),
        refunds(*final(server)) == refunds(*old(server)).push(old(amount).n),
        refunds(*final(used)) == refunds(*old(used)).push(old(amount).n),
        refunds(*final(queued)) == if old(amount).output {
            refunds(*old(queued)).push(old(amount).n)
        } else { refunds(*old(queued)) },
        net(*final(server)) == net(*old(server)) - old(amount).n,
        net(*final(used)) == net(*old(used)) - old(amount).n,
        net(*final(queued)) == net(*old(queued)) - if old(amount).output { old(amount).n as int } else { 0 },
))]
pub(super) fn refund<C: Counter>(
    server: &mut C,
    used: &mut C,
    queued: &mut C,
    amount: &mut Amount,
) {
    ledger::shrink(server, used, queued, amount, 0);
}
