//! Decisions made before a request can be repeated.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Redirect<T> {
    Stop,
    Get,
    Keep(T),
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    (out is Get) <==> !downgrade && ((code == 303 && !head)
        || ((code == 301 || code == 302) && post)),
    (out is Keep) <==> !downgrade && !(out is Get) && replay.is_some()
        && (!moved || empty) && (code == 301 || code == 302 || code == 303 || code == 307 || code == 308),
    match out { Redirect::Keep(b) => replay == Some(b), _ => true },
    moved && !empty ==> !(out is Keep),
    downgrade ==> out is Stop,
))]
pub(super) fn redirect<T>(
    code: u16,
    head: bool,
    post: bool,
    downgrade: bool,
    moved: bool,
    empty: bool,
    replay: Option<T>,
) -> Redirect<T> {
    if downgrade {
        return Redirect::Stop;
    }
    let rewrite = match code {
        303 => !head,
        301 | 302 => post,
        307 | 308 => false,
        _ => return Redirect::Stop,
    };
    match replay {
        _ if rewrite => Redirect::Get,
        Some(body) if !moved || empty => Redirect::Keep(body),
        _ => Redirect::Stop,
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out == (if idempotent { replay } else { None }),
))]
pub(super) fn prepare<T>(replay: Option<T>, idempotent: bool) -> Option<T> {
    if idempotent {
        replay
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out == (if unanswered { *old(prepared) } else { None }),
    *final(prepared) == None::<T>,
))]
pub(super) fn retry_body<T>(prepared: &mut Option<T>, unanswered: bool) -> Option<T> {
    let body = prepared.take();
    if unanswered {
        body
    } else {
        None
    }
}
