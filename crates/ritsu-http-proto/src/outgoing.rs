//! Write only validated fields. Date generation is supplied by the clock adapter.
use super::packed::{matches_name, Entries};
#[cfg(verus_only)]
use super::{
    collect::text_value,
    framing::length_line,
    packed::{fields as records, same, valid},
};
#[cfg(not(ritsu_http_core_only))]
use super::{
    collect::valid_value,
    field_line::write_field,
    framing::{write_length, BodyLength},
    InvalidHeader,
};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::{prelude::*, string::StringSliceAdditionalSpecFns};

#[cfg(verus_only)]
verus! {
pub(super) open spec fn framing_name(k: Seq<u8>) -> bool {
    same(k, super::declared::cl_key()) || same(k, super::declared::te_key())
}
pub(super) open spec fn managed(k: Seq<u8>) -> bool {
    framing_name(k) || same(k,b"connection"@) || same(k,b"keep-alive"@)
        || same(k,b"proxy-connection"@) || same(k,b"te"@) || same(k,b"trailer"@) || same(k,b"upgrade"@)
}
spec fn banned() -> Seq<Seq<u8>> {
    seq![b"authorization"@, b"cache-control"@, b"content-encoding"@, b"content-range"@,
        b"content-type"@, b"cookie"@, b"expect"@, b"host"@, b"location"@, b"proxy-authorization"@,
        b"range"@, b"set-cookie"@]
}
pub(super) closed spec fn forbidden(k: Seq<u8>) -> bool {
    managed(k) || exists|i:int| 0 <= i < 12 && same(k,#[trigger] banned()[i])
}
pub(super) open spec fn allowed(r: Seq<(Seq<u8>,Seq<u8>)>) -> bool {
    forall|i:int| 0 <= i < r.len() ==> !framing_name(#[trigger] r[i].0)
}
pub(super) open spec fn serialized(r: Seq<(Seq<u8>,Seq<u8>)>) -> Seq<u8>
    decreases r.len(),
{
    if r.len() == 0 { Seq::empty() } else {
        r[0].0 + seq![58u8,32u8] + r[0].1 + seq![13u8,10u8] + serialized(r.skip(1))
    }
}
pub(super) open spec fn start_line(start: [&[u8];5]) -> Seq<u8> {
    start@[0]@ + start@[1]@ + start@[2]@ + start@[3]@ + start@[4]@
}
pub(super) open spec fn connection_line(c: Option<&[u8]>) -> Seq<u8> {
    match c { None => Seq::empty(), Some(s) => "Connection: ".spec_bytes() + s@ + seq![13u8,10u8] }
}
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == managed(name@)))]
pub(super) fn is_managed(name: &[u8]) -> bool {
    matches_name(name, b"connection")
        || matches_name(name, "content-length".as_bytes())
        || matches_name(name, b"keep-alive")
        || matches_name(name, b"proxy-connection")
        || matches_name(name, b"te")
        || matches_name(name, b"trailer")
        || matches_name(name, "transfer-encoding".as_bytes())
        || matches_name(name, b"upgrade")
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == forbidden(name@)))]
pub(super) fn is_forbidden_trailer(name: &[u8]) -> bool {
    if is_managed(name) {
        return true;
    }
    let names: [&[u8]; 12] = [
        b"authorization",
        b"cache-control",
        b"content-encoding",
        b"content-range",
        b"content-type",
        b"cookie",
        b"expect",
        b"host",
        b"location",
        b"proxy-authorization",
        b"range",
        b"set-cookie",
    ];
    let mut i = 0;
    #[cfg(verus_only)]
    proof! {
        assert forall|j:int| 0 <= j < 12 implies #[trigger] names@[j]@ == banned()[j] by {
            assert(j==0 || j==1 || j==2 || j==3 || j==4 || j==5 || j==6 || j==7 || j==8 || j==9 || j==10 || j==11);
        }
    }
    #[cfg_attr(verus_only, verus_spec(invariant i <= 12, !managed(name@),
        forall|j:int| 0 <= j < 12 ==> #[trigger] names@[j]@ == banned()[j],
        forall|j:int| 0 <= j < i ==> !same(name@,#[trigger] banned()[j]), decreases 12 - i))]
    while i < names.len() {
        if matches_name(name, names[i]) {
            #[cfg(verus_only)]
            proof! { assert(same(name@,banned()[i as int])); }
            return true;
        }
        i += 1;
    }
    false
}

#[cfg_attr(verus_only, verus_spec(ok => requires valid(entries.0@), ensures ok ==> allowed(records(entries.0@))))]
fn check(entries: Entries<'_>, switching: bool) -> bool {
    let mut rest = entries;
    #[cfg(verus_only)]
    proof_decl! { let ghost r = records(entries.0@); let ghost mut i = 0int; }
    #[cfg(verus_only)]
    proof! { assert(r.skip(0) =~= r); }
    #[cfg_attr(verus_only, verus_spec(
        invariant valid(rest.0@), 0 <= i <= r.len(), records(rest.0@) == r.skip(i), r == records(entries.0@),
            forall|j:int| 0 <= j < i ==> !framing_name(#[trigger] r[j].0),
        decreases rest.0.len(),
    ))]
    while !rest.0.is_empty() {
        let Some((_, name, _value)) = rest.split() else {
            return false;
        };
        if is_managed(name) && !(switching && matches_name(name, b"upgrade")) {
            return false;
        }
        #[cfg(verus_only)]
        proof! {
            assert(r.skip(i) == seq![(name@, _value@)] + records(rest.0@));
            assert(r.skip(i)[0] == (name@, _value@));
            assert(r.skip(i).len() == 1 + records(rest.0@).len());
            assert(r.skip(i).len() == r.len() - i);
            assert(i < r.len());
            assert(r[i] == r.skip(i)[0]);
            assert(r[i].0 == name@);
            super::declared::key_sizes();
            assert(!framing_name(name@));
            assert(records(rest.0@) =~= r.skip(i).skip(1));
            assert(records(rest.0@) =~= r.skip(i+1));
            i = i + 1;
        }
    }
    #[cfg(verus_only)]
    proof! { assert(records(rest.0@).len() == 0); assert(i == r.len()); }
    true
}

#[cfg(not(ritsu_http_core_only))]
#[cfg_attr(verus_only, verus_spec(requires valid(entries.0@), ensures final(out)@ == old(out)@ + serialized(records(entries.0@))))]
pub(super) fn fields(out: &mut Vec<u8>, entries: Entries<'_>) {
    let mut rest = entries;
    #[cfg_attr(verus_only, verus_spec(
        invariant valid(rest.0@), out@ + serialized(records(rest.0@)) == old(out)@ + serialized(records(entries.0@)),
        decreases rest.0.len(),
    ))]
    while !rest.0.is_empty() {
        #[cfg(verus_only)]
        proof_decl! { let ghost r = records(rest.0@); }
        #[expect(
            clippy::unwrap_used,
            reason = "fields' invariant makes each nonempty suffix start with a full entry"
        )]
        let (_, name, value) = rest.split().unwrap();
        write_field(out, name, value);
        #[cfg(verus_only)]
        proof! {
            assert(r[0] == (name@, value@));
            assert(r.skip(1) =~= records(rest.0@));
            assert(out@ + serialized(records(rest.0@)) =~= old(out)@ + serialized(records(entries.0@)));
        }
    }
    #[cfg(verus_only)]
    proof! { assert(rest.0.len() == 0); assert(records(rest.0@).len() == 0); assert(out@ =~= old(out)@ + serialized(records(entries.0@))); }
}

#[cfg_attr(verus_only, verus_spec(result =>
    requires valid(entries.0@),
    ensures result.is_err() ==> final(out)@ == old(out)@,
        result.is_ok() ==> allowed(records(entries.0@)) &&
            (connection.is_some() ==> text_value(connection.unwrap()@)) &&
            final(out)@ == old(out)@ + method@ + b" "@ + target@ + b" HTTP/1.1"@ + b"\r\n"@
                + serialized(records(entries.0@)) + connection_line(connection) + length_line(length) + seq![13u8,10u8],
))]
#[cfg(not(ritsu_http_core_only))]
pub(super) fn write_request(
    out: &mut Vec<u8>,
    method: &[u8],
    target: &[u8],
    entries: Entries<'_>,
    length: BodyLength,
    connection: Option<&[u8]>,
    switching: bool,
) -> Result<(), InvalidHeader> {
    let start: [&[u8]; 5] = [method, b" ", target, b" HTTP/1.1", b"\r\n"];
    // Infer the absent callback type without a function pointer (unsupported by Verus).
    let date = false.then_some(|_: &mut Vec<u8>| {});
    let result = write_head(out, start, entries, length, connection, switching, date);
    #[cfg(verus_only)]
    proof! {
        if result.is_ok() {
            assert(start_line(start) == method@ + b" "@ + target@ + b" HTTP/1.1"@ + b"\r\n"@);
            assert(out@ =~= old(out)@ + method@ + b" "@ + target@ + b" HTTP/1.1"@ + b"\r\n"@
                + serialized(records(entries.0@)) + connection_line(connection) + length_line(length) + seq![13u8,10u8]);
        }
    }
    result
}

#[cfg_attr(verus_only, verus_spec(result =>
    requires valid(entries.0@),
        date.is_some() ==> (forall|v:&mut Vec<u8>| call_requires(date.unwrap(),(v,))),
        date.is_some() ==> (forall|v:&mut Vec<u8>| call_ensures(date.unwrap(),(v,),()) ==> exists|s:Seq<u8>| #[trigger] text_value(s) && final(v)@ == v@ + s),
    ensures result.is_err() ==> final(out)@ == old(out)@,
        result.is_ok() ==> ({
            let prefix = old(out)@ + start_line(start) + serialized(records(entries.0@));
            let tail = connection_line(connection) + length_line(length) + seq![13u8,10u8];
            &&& allowed(records(entries.0@))
            &&& match connection { None => true, Some(v) => text_value(v@) }
            &&& if date.is_some() { exists|s:Seq<u8>| #[trigger] text_value(s) && final(out)@ == prefix + "Date: ".spec_bytes() + s + seq![13u8,10u8] + tail }
                else { final(out)@ == prefix + tail }
        }),
))]
#[cfg(not(ritsu_http_core_only))]
pub(super) fn write_head(
    out: &mut Vec<u8>,
    start: [&[u8]; 5],
    entries: Entries<'_>,
    length: BodyLength,
    connection: Option<&[u8]>,
    switching: bool,
    date: Option<impl FnOnce(&mut Vec<u8>)>,
) -> Result<(), InvalidHeader> {
    if !check(entries, switching) {
        return Err(InvalidHeader::Name);
    }
    if let Some(v) = connection {
        if !valid_value(v) {
            return Err(InvalidHeader::Value);
        }
    }
    out.extend_from_slice(start[0]);
    out.extend_from_slice(start[1]);
    out.extend_from_slice(start[2]);
    out.extend_from_slice(start[3]);
    out.extend_from_slice(start[4]);
    #[cfg(verus_only)]
    proof! { assert(out@ =~= old(out)@ + start_line(start)); }
    fields(out, entries);
    if let Some(date) = date {
        out.extend_from_slice("Date: ".as_bytes());
        date(out);
        out.extend_from_slice(&[13u8, 10]);
    }
    #[cfg(verus_only)]
    proof_decl! { let ghost prefix = out@; }
    if let Some(v) = connection {
        out.extend_from_slice("Connection: ".as_bytes());
        out.extend_from_slice(v);
        out.extend_from_slice(&[13u8, 10]);
    }
    #[cfg(verus_only)]
    proof! { assert(out@ =~= prefix + connection_line(connection)); }
    write_length(out, length);
    Ok(())
}
